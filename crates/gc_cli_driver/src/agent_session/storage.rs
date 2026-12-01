use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::model::{
    SESSION_SCHEMA, SNAPSHOT_SCHEMA, SessionRecord, SnapshotFile, WorkspaceSnapshot,
};
use super::*;

const MAX_SNAPSHOT_FILES: usize = 4096;
const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024 * 1024;

pub(super) struct SessionPaths {
    pub(super) live_root: PathBuf,
    pub(super) store_root: PathBuf,
    pub(super) transaction_root: PathBuf,
    pub(super) workspace_root: PathBuf,
    pub(super) state_path: PathBuf,
}

fn session_error(code: &'static str, message: impl Into<String>, session: &str) -> CliError {
    cli_err_with_context(
        EX_IO,
        code,
        message,
        json!({"operation": "agent-session", "session": session}),
    )
}

pub(super) fn validate_session_id(session: &str) -> Result<(), CliError> {
    let valid = !session.is_empty()
        && session.len() <= 64
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if valid {
        Ok(())
    } else {
        Err(session_error(
            "session/invalid-id",
            "session ID must use 1..64 ASCII letters, digits, '-' or '_'",
            session,
        ))
    }
}

pub(super) fn resolve_paths(
    cli: &Cli,
    pkg: &Path,
    session: &str,
) -> Result<SessionPaths, CliError> {
    validate_session_id(session)?;
    let (_manifest, package_root) = crate::pkg_manifest_authority::load(cli, pkg)
        .map_err(|error| session_error("session/package-invalid", error, session))?;
    let package_root = if package_root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        package_root
    };
    let live_root = package_root.canonicalize().map_err(|error| {
        session_error(
            "session/package-unavailable",
            format!("package root is unavailable: {error}"),
            session,
        )
    })?;
    let store_root = live_root.join(".genesis/agent-sessions");
    let transaction_root = store_root.join("transactions").join(session);
    Ok(SessionPaths {
        workspace_root: transaction_root.join("workspace"),
        state_path: transaction_root.join("session.json"),
        live_root,
        store_root,
        transaction_root,
    })
}

pub(super) fn package_manifest_name(pkg: &Path) -> Result<String, CliError> {
    pkg.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            cli_err(
                EX_PARSE,
                "session/package-path",
                "package path has no file name",
            )
        })
}

fn relative_path(root: &Path, path: &Path, session: &str) -> Result<String, CliError> {
    let relative = path.strip_prefix(root).map_err(|_| {
        session_error(
            "session/snapshot-escape",
            "snapshot input escapes the package root",
            session,
        )
    })?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => {
                let value = value.to_str().ok_or_else(|| {
                    session_error(
                        "session/snapshot-path",
                        "snapshot paths must be valid UTF-8",
                        session,
                    )
                })?;
                parts.push(value.to_string());
            }
            _ => {
                return Err(session_error(
                    "session/snapshot-path",
                    "snapshot paths must be normalized and base-relative",
                    session,
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(session_error(
            "session/snapshot-path",
            "snapshot paths must name a file",
            session,
        ));
    }
    let relative = parts.join("/");
    if valid_relative_path_material(&relative) {
        Ok(relative)
    } else {
        Err(session_error(
            "session/snapshot-path",
            "snapshot paths must use canonical base-relative path material",
            session,
        ))
    }
}

pub(super) fn valid_relative_path_material(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn validated_snapshot_input(
    root: &Path,
    input: &Path,
    session: &str,
) -> Result<(String, PathBuf), CliError> {
    let relative = relative_path(root, input, session)?;
    let mut candidate = root.to_path_buf();
    for segment in relative.split('/') {
        candidate.push(segment);
        let metadata = fs::symlink_metadata(&candidate).map_err(|error| {
            session_error(
                "session/snapshot-read",
                format!("cannot inspect snapshot input: {error}"),
                session,
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(session_error(
                "session/snapshot-file",
                "snapshot inputs and their parent paths must not be symlinks",
                session,
            ));
        }
    }
    let canonical = gc_pkg::resolve_package_path(&candidate).map_err(|error| {
        session_error(
            "session/snapshot-read",
            format!("cannot resolve snapshot input: {error}"),
            session,
        )
    })?;
    if canonical != candidate || !canonical.starts_with(root) {
        return Err(session_error(
            "session/snapshot-escape",
            "snapshot input does not resolve canonically beneath the package root",
            session,
        ));
    }
    Ok((relative, canonical))
}

pub(super) fn blob_identity(bytes: &[u8]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"GCv0.2\0agent-session-blob-v0.1\0");
    hasher.update(bytes);
    hasher.finalize().to_hex().to_string()
}

fn snapshot_identity(files: &[SnapshotFile]) -> String {
    let payload = json!({"schema": SNAPSHOT_SCHEMA, "files": files});
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"GCv0.2\0workspace-snapshot-v0.1\0");
    hasher.update(json_canonical_string(&payload).as_bytes());
    hasher.finalize().to_hex().to_string()
}

pub(super) fn read_object(
    store_root: &Path,
    blob: &str,
    expected_bytes: u64,
    session: &str,
) -> Result<Vec<u8>, CliError> {
    let read_error = |error| {
        session_error(
            "session/snapshot-missing",
            format!("cannot read snapshot object: {error}"),
            session,
        )
    };
    if expected_bytes > MAX_SNAPSHOT_BYTES {
        return Err(session_error(
            "session/snapshot-limit",
            "snapshot object exceeds the byte limit",
            session,
        ));
    }
    let file = fs::File::open(store_root.join("objects").join(blob)).map_err(read_error)?;
    let mut bytes = Vec::new();
    file.take(expected_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if blob_identity(&bytes) != blob || bytes.len() as u64 != expected_bytes {
        return Err(session_error(
            "session/snapshot-mismatch",
            "snapshot object identity verification failed",
            session,
        ));
    }
    Ok(bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    fs::create_dir_all(parent)?;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let (tmp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let name = format!(".genesis-tmp-{}-{id}", crate::platform_process_id());
        if path
            .file_name()
            .is_some_and(|target| target.eq_ignore_ascii_case(std::ffi::OsStr::new(&name)))
        {
            continue;
        }
        let tmp = parent.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

struct ClosureCapture<'a> {
    root: &'a Path,
    store_root: &'a Path,
    session: &'a str,
    records: BTreeMap<String, SnapshotFile>,
    remaining: u64,
}

impl ClosureCapture<'_> {
    fn file_limit(&self) -> CliError {
        session_error(
            "session/snapshot-limit",
            format!("snapshot exceeds {MAX_SNAPSHOT_FILES} files"),
            self.session,
        )
    }

    fn file(&mut self, input: &Path, max_file_bytes: u64) -> Result<SnapshotFile, CliError> {
        let (relative, path) = validated_snapshot_input(self.root, input, self.session)?;
        let input_limit = || {
            session_error(
                "session/snapshot-limit",
                format!("snapshot input exceeds its {max_file_bytes}-byte limit"),
                self.session,
            )
        };
        if let Some(record) = self.records.get(&relative) {
            if record.bytes > max_file_bytes {
                return Err(input_limit());
            }
            return Ok(record.clone());
        }
        if self.records.len() >= MAX_SNAPSHOT_FILES {
            return Err(self.file_limit());
        }
        let read_error = |error| {
            session_error(
                "session/snapshot-read",
                format!("cannot read snapshot input: {error}"),
                self.session,
            )
        };
        if !fs::symlink_metadata(&path).map_err(read_error)?.is_file() {
            return Err(session_error(
                "session/snapshot-file",
                "snapshot inputs must be regular files",
                self.session,
            ));
        }
        let file = fs::File::open(&path).map_err(read_error)?;
        let metadata = file.metadata().map_err(read_error)?;
        if !metadata.is_file() {
            return Err(session_error(
                "session/snapshot-file",
                "snapshot inputs must be regular files",
                self.session,
            ));
        }
        let byte_limit = || {
            session_error(
                "session/snapshot-limit",
                format!("snapshot exceeds {MAX_SNAPSHOT_BYTES} bytes"),
                self.session,
            )
        };
        if metadata.len() > max_file_bytes {
            return Err(input_limit());
        }
        if metadata.len() > self.remaining {
            return Err(byte_limit());
        }
        let mut bytes = Vec::new();
        file.take(self.remaining.min(max_file_bytes) + 1)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        let size = bytes.len() as u64;
        if size > max_file_bytes {
            return Err(input_limit());
        }
        self.remaining = self.remaining.checked_sub(size).ok_or_else(byte_limit)?;
        let blob = blob_identity(&bytes);
        let object = self.store_root.join("objects").join(&blob);
        if object.exists() {
            read_object(self.store_root, &blob, size, self.session)?;
        } else {
            write_atomic(&object, &bytes).map_err(|error| {
                session_error(
                    "session/store-write",
                    format!("cannot persist snapshot object: {error}"),
                    self.session,
                )
            })?;
        }
        let record = SnapshotFile {
            path: relative.clone(),
            blob,
            bytes: size,
        };
        self.records.insert(relative, record.clone());
        Ok(record)
    }
}

pub(super) fn capture_snapshot(
    cli: &Cli,
    paths: &SessionPaths,
    source_root: &Path,
    package_manifest: &str,
    session: &str,
) -> Result<WorkspaceSnapshot, CliError> {
    capture_package_closure(
        &resolved_coreform_frontend(cli)?,
        &paths.store_root,
        source_root,
        package_manifest,
        session,
    )
    .map(|closure| closure.snapshot)
}

pub(super) struct PackageClosure {
    pub(super) snapshot: WorkspaceSnapshot,
    pub(super) manifests: BTreeSet<String>,
}

pub(super) fn capture_package_closure(
    frontend: &gc_obligations::CoreformFrontend,
    store_root: &Path,
    source_root: &Path,
    package_manifest: &str,
    session: &str,
) -> Result<PackageClosure, CliError> {
    let source_root = gc_pkg::resolve_package_path(source_root).map_err(|error| {
        session_error(
            "session/snapshot-read",
            format!("cannot resolve snapshot root: {error}"),
            session,
        )
    })?;
    let mut capture = ClosureCapture {
        root: &source_root,
        store_root,
        session,
        records: BTreeMap::new(),
        remaining: MAX_SNAPSHOT_BYTES,
    };
    // Manifest dependencies are portable, package-relative paths. Resolve each unique
    // manifest once, and charge files shared by multiple packages only once.
    let mut manifests = BTreeSet::from([source_root.join(package_manifest)]);
    let mut visited = BTreeSet::new();
    let mut manifest_paths = BTreeSet::new();
    while let Some(path) = manifests.pop_first() {
        if !visited.insert(path.clone()) {
            continue;
        }
        let record = capture.file(&path, gc_pkg::PACKAGE_MANIFEST_SOURCE_LIMIT)?;
        let bytes = read_object(store_root, &record.blob, record.bytes, session)?;
        let (manifest, package_root) = gc_obligations::package_manifest_from_snapshot(
            &path, &bytes, frontend,
        )
        .map_err(|error| session_error("session/package-invalid", error.to_string(), session))?;
        manifest_paths.insert(record.path);
        for module in &manifest.modules {
            capture.file(&package_root.join(&module.path), MAX_SNAPSHOT_BYTES)?;
        }
        if let Some(caps) = manifest.caps_policy {
            capture.file(&package_root.join(caps), MAX_SNAPSHOT_BYTES)?;
        }
        for dependency in manifest.dependencies {
            let path = package_root.join(dependency.path);
            let path = if path.is_dir() {
                path.join("package.toml")
            } else {
                path
            };
            if !visited.contains(&path) {
                manifests.insert(path);
            }
        }
        if manifests.len() + visited.len() > MAX_SNAPSHOT_FILES {
            return Err(capture.file_limit());
        }
    }
    let records = capture.records.into_values().collect::<Vec<_>>();
    let identity = snapshot_identity(&records);
    let snapshot = WorkspaceSnapshot {
        schema: SNAPSHOT_SCHEMA.to_string(),
        identity: identity.clone(),
        files: records,
    };
    let encoded = format!(
        "{}\n",
        json_canonical_string(&serde_json::to_value(&snapshot).map_err(|error| {
            session_error(
                "session/state-invalid",
                format!("cannot encode snapshot: {error}"),
                session,
            )
        })?)
    );
    write_atomic(
        &store_root
            .join("snapshots")
            .join(format!("{identity}.json")),
        encoded.as_bytes(),
    )
    .map_err(|error| {
        session_error(
            "session/store-write",
            format!("cannot persist snapshot manifest: {error}"),
            session,
        )
    })?;
    Ok(PackageClosure {
        snapshot,
        manifests: manifest_paths,
    })
}

pub(super) fn load_snapshot(
    paths: &SessionPaths,
    identity: &str,
    session: &str,
) -> Result<WorkspaceSnapshot, CliError> {
    let bytes = fs::read(
        paths
            .store_root
            .join("snapshots")
            .join(format!("{identity}.json")),
    )
    .map_err(|error| {
        session_error(
            "session/snapshot-missing",
            format!("cannot read snapshot manifest: {error}"),
            session,
        )
    })?;
    let snapshot: WorkspaceSnapshot = serde_json::from_slice(&bytes).map_err(|error| {
        session_error(
            "session/state-invalid",
            format!("snapshot manifest is invalid: {error}"),
            session,
        )
    })?;
    if snapshot.schema != SNAPSHOT_SCHEMA
        || snapshot.identity != identity
        || snapshot_identity(&snapshot.files) != identity
    {
        return Err(session_error(
            "session/snapshot-mismatch",
            "snapshot identity verification failed",
            session,
        ));
    }
    if snapshot.files.len() > MAX_SNAPSHOT_FILES
        || snapshot
            .files
            .windows(2)
            .any(|pair| pair[0].path >= pair[1].path)
        || snapshot
            .files
            .iter()
            .map(|file| file.bytes)
            .fold(0_u64, u64::saturating_add)
            > MAX_SNAPSHOT_BYTES
        || snapshot.files.iter().any(|file| {
            !valid_relative_path_material(&file.path)
                || !is_hex64(&file.blob)
                || file.bytes > MAX_SNAPSHOT_BYTES
        })
    {
        return Err(session_error(
            "session/snapshot-mismatch",
            "snapshot ordering, uniqueness, or bounds verification failed",
            session,
        ));
    }
    Ok(snapshot)
}

pub(super) fn materialize_snapshot(
    store_root: &Path,
    snapshot: &WorkspaceSnapshot,
    destination: &Path,
    session: &str,
) -> Result<(), CliError> {
    if destination.exists() {
        fs::remove_dir_all(destination).map_err(|error| {
            session_error(
                "session/workspace-write",
                format!("cannot clear transaction workspace: {error}"),
                session,
            )
        })?;
    }
    fs::create_dir_all(destination).map_err(|error| {
        session_error(
            "session/workspace-write",
            format!("cannot create transaction workspace: {error}"),
            session,
        )
    })?;
    for file in &snapshot.files {
        if !valid_relative_path_material(&file.path) {
            return Err(session_error(
                "session/snapshot-mismatch",
                "snapshot path material verification failed",
                session,
            ));
        }
        let bytes = read_object(store_root, &file.blob, file.bytes, session)?;
        write_atomic(&destination.join(&file.path), &bytes).map_err(|error| {
            session_error(
                "session/workspace-write",
                format!("cannot materialize transaction workspace: {error}"),
                session,
            )
        })?;
    }
    Ok(())
}

pub(super) fn save_state(paths: &SessionPaths, state: &SessionRecord) -> Result<(), CliError> {
    let encoded = format!(
        "{}\n",
        json_canonical_string(&serde_json::to_value(state).map_err(|error| {
            session_error(
                "session/state-invalid",
                format!("cannot encode transaction state: {error}"),
                &state.session,
            )
        })?)
    );
    write_atomic(&paths.state_path, encoded.as_bytes()).map_err(|error| {
        session_error(
            "session/state-write",
            format!("cannot persist transaction state: {error}"),
            &state.session,
        )
    })
}

pub(super) fn load_state(paths: &SessionPaths, session: &str) -> Result<SessionRecord, CliError> {
    let bytes = fs::read(&paths.state_path).map_err(|error| {
        session_error(
            "session/not-found",
            format!("transaction does not exist: {error}"),
            session,
        )
    })?;
    let state: SessionRecord = serde_json::from_slice(&bytes).map_err(|error| {
        session_error(
            "session/state-invalid",
            format!("transaction state is invalid: {error}"),
            session,
        )
    })?;
    if state.schema != SESSION_SCHEMA || state.session != session {
        return Err(session_error(
            "session/state-invalid",
            "transaction identity does not match its state record",
            session,
        ));
    }
    let identities_valid = is_hex64(&state.base_snapshot)
        && is_hex64(&state.current_snapshot)
        && state.patches.iter().all(|patch| {
            is_hex64(&patch.patch)
                && is_hex64(&patch.before_snapshot)
                && is_hex64(&patch.after_snapshot)
                && patch.acceptance.as_deref().is_none_or(is_hex64)
        })
        && state.verification.as_ref().is_none_or(|verification| {
            is_hex64(&verification.snapshot) && is_hex64(&verification.acceptance)
        });
    let mut expected = state.base_snapshot.as_str();
    let chain_valid = state.patches.iter().all(|patch| {
        let valid = patch.before_snapshot == expected;
        expected = patch.after_snapshot.as_str();
        valid
    }) && expected == state.current_snapshot;
    let verification_valid = state
        .verification
        .as_ref()
        .is_none_or(|verification| verification.snapshot == state.current_snapshot);
    let applied_valid = state.status != super::model::SessionStatus::Applied
        || state
            .verification
            .as_ref()
            .is_some_and(|verification| verification.obligations_ok);
    if state.patches.len() > MAX_SNAPSHOT_FILES
        || !identities_valid
        || !chain_valid
        || !verification_valid
        || !applied_valid
    {
        return Err(session_error(
            "session/state-invalid",
            "transaction patch chain or verification identity is invalid",
            session,
        ));
    }
    Ok(state)
}

pub(super) fn snapshot_contains(snapshot: &WorkspaceSnapshot, relative: &str) -> bool {
    snapshot.files.iter().any(|file| file.path == relative)
}
