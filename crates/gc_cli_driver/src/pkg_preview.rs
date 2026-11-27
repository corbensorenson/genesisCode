use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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

pub(crate) struct PackagePreview {
    scratch: PrivateDirectory,
    output: PrivateDirectory,
    pub(crate) evidence: EvidenceStore,
    pub(crate) manifest: PathBuf,
    pub(crate) log: PathBuf,
    pub(crate) caps_override: Option<PathBuf>,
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
        let manifest =
            crate::agent_session::materialize_package_preview(frontend, pkg, &scratch.path)?;
        let caps_override = caps_override
            .map(|policy| {
                let input = gc_pkg::resolve_package_path(policy).map_err(preview_error)?;
                if let Ok(relative) = input.strip_prefix(&package) {
                    let captured = scratch.path.join("workspace").join(relative);
                    if captured.is_file() {
                        return Ok(captured);
                    }
                }
                let captured = scratch.path.join("override.toml");
                fs::copy(input, &captured).map_err(preview_error)?;
                Ok(captured)
            })
            .transpose()?;
        let output = PrivateDirectory::create(&temp_root, "genesis-preview-")?;
        let evidence = EvidenceStore::open(&output.path).map_err(preview_error)?;
        let log = external_log.unwrap_or_else(|| output.path.join("preview.gclog"));
        Ok(Self {
            scratch,
            output,
            manifest,
            evidence,
            log,
            caps_override,
        })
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
