use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use gc_kernel::{MemLimits, StepLimit};
use gc_obligations::{CoreformFrontend, EvidenceStore};

use crate::{CliError, EX_IO, cli_err};

fn preview_error(e: impl std::fmt::Display) -> CliError {
    cli_err(EX_IO, "pkg/self-optimize", e.to_string())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn same_entry(left: &Path, right: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (left.metadata()?, right.metadata()?);
        Ok(a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(target_os = "wasi")]
    {
        let (a, b) = (rustix::fs::stat(left)?, rustix::fs::stat(right)?);
        Ok(a.st_dev == b.st_dev && a.st_ino == b.st_ino)
    }
    #[cfg(windows)]
    {
        same_file::is_same_file(left, right)
    }
}

fn outside_directory(path: &Path, package: &Path) -> Result<PathBuf, CliError> {
    let resolved = gc_pkg::resolve_package_path(path).map_err(preview_error)?;
    for ancestor in resolved.ancestors() {
        let ancestor = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        if same_entry(ancestor, package).map_err(preview_error)? {
            return Err(preview_error(format!(
                "preview output must be outside the package directory: {}",
                path.display()
            )));
        }
    }
    Ok(resolved)
}

fn read_preview_input(path: &Path) -> io::Result<Vec<u8>> {
    let path = gc_pkg::resolve_package_path(path)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "preview input must be a regular file",
        ));
    }
    let end = meta
        .len()
        .checked_add(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "preview input is too large"))?;
    let mut bytes = Vec::new();
    file.take(end).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "preview input changed size during capture",
        ));
    }
    Ok(bytes)
}

pub(crate) struct PackagePreview {
    scratch: PrivateDirectory,
    output: PrivateDirectory,
    pub(crate) evidence: EvidenceStore,
    pub(crate) snapshots: crate::agent_session::PackagePreviewSnapshots,
    pub(crate) log: PathBuf,
    pub(crate) caps_override: Option<PathBuf>,
    pub(crate) frontend: CoreformFrontend,
    toolchain_hash: Option<String>,
    caps_hash: Option<String>,
}

impl PackagePreview {
    pub(crate) fn prepare(
        pkg: &Path,
        log: Option<&Path>,
        frontend: &CoreformFrontend,
        caps: &Path,
        caps_override: Option<&Path>,
    ) -> Result<Self, CliError> {
        let package = gc_pkg::resolve_package_path(parent(pkg)).map_err(preview_error)?;
        #[cfg(not(target_os = "wasi"))]
        let temp = std::env::temp_dir();
        #[cfg(target_os = "wasi")]
        let temp = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let temp_root = outside_directory(&temp, &package).map_err(|e| {
            preview_error(format!(
                "preview requires a writable temporary directory outside the package ({}): {}",
                temp.display(),
                e.json.message
            ))
        })?;
        let external_log = log
            .map(|path| {
                let directory = outside_directory(parent(path), &package)?;
                let name = path
                    .file_name()
                    .ok_or_else(|| preview_error("preview log requires a filename"))?;
                let target = directory.join(name);
                match fs::symlink_metadata(&target) {
                    Ok(entry) if entry.is_file() => {
                        let artifact = match frontend {
                            CoreformFrontend::Selfhost(config) => config.artifact.as_deref(),
                            CoreformFrontend::Rust => None,
                        };
                        for input in [caps].into_iter().chain(caps_override).chain(artifact) {
                            if same_entry(input, &target).map_err(preview_error)? {
                                return Err(preview_error("preview log would replace an input policy or toolchain artifact"));
                            }
                        }
                    }
                    Ok(_) => return Err(preview_error("preview log must name a regular file or a new directory entry")),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(preview_error(error)),
                }
                Ok(target)
            })
            .transpose()?;
        let scratch = PrivateDirectory::create(&temp_root, "genesis-candidate-")?;
        let output = PrivateDirectory::create(&temp_root, "genesis-preview-")?;
        let evidence = EvidenceStore::open(&output.path).map_err(preview_error)?;

        let mut frontend = frontend.clone();
        let toolchain_hash = match &mut frontend {
            CoreformFrontend::Selfhost(config) => match &mut config.artifact {
                Some(path) => {
                    let bytes = read_preview_input(path).map_err(preview_error)?;
                    let captured = scratch.path.join("toolchain.gc");
                    fs::write(&captured, &bytes).map_err(preview_error)?;
                    *path = captured;
                    Some(blake3::hash(&bytes).to_hex().to_string())
                }
                None => None,
            },
            CoreformFrontend::Rust => None,
        };
        let snapshots =
            crate::agent_session::materialize_package_preview(&frontend, pkg, &scratch.path)?;
        let (caps_override, caps_hash) = if let Some(policy) = caps_override {
            let input = gc_pkg::resolve_package_path(policy).map_err(preview_error)?;
            let source = input
                .strip_prefix(&package)
                .ok()
                .map(|relative| parent(&snapshots.original).join(relative))
                .filter(|captured| captured.is_file())
                .unwrap_or(input);
            let bytes = read_preview_input(&source).map_err(preview_error)?;
            let captured = scratch.path.join("override.toml");
            fs::write(&captured, &bytes).map_err(preview_error)?;
            (
                Some(captured),
                Some(blake3::hash(&bytes).to_hex().to_string()),
            )
        } else {
            (None, None)
        };
        let log = external_log.unwrap_or_else(|| output.path.join("preview.gclog"));
        Ok(Self {
            scratch,
            output,
            snapshots,
            evidence,
            log,
            caps_override,
            frontend,
            toolchain_hash,
            caps_hash,
        })
    }

    pub(crate) fn retain_execution_profile(
        &self,
        step_limit: StepLimit,
        mem_limits: MemLimits,
    ) -> Result<String, CliError> {
        let retain =
            |path: Option<&Path>, expected: Option<&str>| -> Result<Option<String>, CliError> {
                match (path, expected) {
                    (Some(path), Some(expected)) => {
                        let bytes = read_preview_input(path).map_err(preview_error)?;
                        let observed = self.evidence.put_bytes(&bytes).map_err(preview_error)?;
                        if observed != expected {
                            return Err(preview_error(
                                "captured preview input changed before validation",
                            ));
                        }
                        Ok(Some(observed))
                    }
                    (None, None) => Ok(None),
                    _ => Err(preview_error("missing captured preview input")),
                }
            };
        let frontend = match &self.frontend {
            CoreformFrontend::Rust => serde_json::json!({"name": "rust-parity"}),
            CoreformFrontend::Selfhost(config) => serde_json::json!({
                "name": "selfhost",
                "bootstrap_mode": crate::bootstrap_mode_label(config.bootstrap_mode),
                "artifact": retain(config.artifact.as_deref(), self.toolchain_hash.as_deref())?,
            }),
        };
        let profile = serde_json::json!({
            "kind": "genesis/package-preview-profile-v0.1",
            "version": env!("CARGO_PKG_VERSION"),
            "frontend": frontend,
            "backend": "compiled",
            "host_observation": "pure",
            "caps_override": retain(self.caps_override.as_deref(), self.caps_hash.as_deref())?,
            "step_limit": step_limit.resolve(),
            "memory": {
                "alloc_units": mem_limits.max_alloc_units,
                "live_units": mem_limits.max_live_units,
                "pair_cells": mem_limits.max_pair_cells,
                "vec_len": mem_limits.max_vec_len,
                "map_len": mem_limits.max_map_len,
                "bytes_len": mem_limits.max_bytes_len,
                "string_len": mem_limits.max_string_len,
            },
        });
        self.evidence
            .put_bytes(crate::json_canonical_string(&profile).as_bytes())
            .map_err(preview_error)
    }

    pub(crate) fn finish(mut self, log: &str) -> Result<(), CliError> {
        self.scratch.remove().map_err(preview_error)?;
        crate::agent_session::write_atomic(&self.log, log.as_bytes()).map_err(preview_error)?;
        self.output.keep = true;
        Ok(())
    }
}

struct PrivateDirectory {
    path: PathBuf,
    keep: bool,
}

impl PrivateDirectory {
    fn create(parent: &Path, prefix: &str) -> Result<Self, CliError> {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        loop {
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).map_err(preview_error)?;
            let path = parent.join(format!("{prefix}{:032x}", u128::from_le_bytes(nonce)));
            match builder.create(&path) {
                Ok(()) => return Ok(Self { path, keep: false }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(preview_error(error)),
            }
        }
    }

    fn remove(&mut self) -> io::Result<()> {
        remove_private_tree(&self.path)?;
        self.keep = true;
        Ok(())
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if !self.keep {
            let _ = remove_private_tree(&self.path);
        }
    }
}

#[cfg(not(target_os = "wasi"))]
fn remove_private_tree(root: &Path) -> io::Result<()> {
    fs::remove_dir_all(root)
}

#[cfg(target_os = "wasi")]
fn remove_private_tree(root: &Path) -> io::Result<()> {
    // A Preview 1 readdir cookie can change when a sibling is removed. Read
    // each whole directory before deleting any entries from it.
    let mut pending = vec![(root.to_owned(), false)];
    while let Some((directory, children_removed)) = pending.pop() {
        if children_removed {
            fs::remove_dir(directory)?;
            continue;
        }
        let entries = fs::read_dir(&directory)?.collect::<io::Result<Vec<_>>>()?;
        pending.push((directory, true));
        for entry in entries {
            if entry.file_type()?.is_dir() {
                pending.push((entry.path(), false));
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}
