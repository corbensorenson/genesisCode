use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::{CliError, json_canonical_string};

use super::model::{SnapshotFile, WorkspaceSnapshot};
use super::storage::{self, materialize_snapshot, package_manifest_name};
use super::{ApplyAuthority, ApplyWorkspace, session_error};

/// Both sides of a proposal come from the same verified closure capture.
pub(crate) struct PackagePreviewSnapshots {
    pub(crate) original: PathBuf,
    pub(crate) candidate: PathBuf,
    original_closure: storage::PackageClosure,
    store_root: PathBuf,
}

pub(crate) fn materialize_package_preview(
    frontend: &gc_obligations::CoreformFrontend,
    pkg: &Path,
    private_root: &Path,
) -> Result<PackagePreviewSnapshots, CliError> {
    let name = package_manifest_name(pkg)?;
    let parent = pkg
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let store_root = private_root.join("snapshot");
    let original = private_root.join("original");
    let candidate = private_root.join("workspace");
    let closure =
        storage::capture_package_closure(frontend, &store_root, parent, &name, "self-optimize")?;
    materialize_snapshot(&store_root, &closure.snapshot, &original, "self-optimize")?;
    materialize_snapshot(&store_root, &closure.snapshot, &candidate, "self-optimize")?;
    Ok(PackagePreviewSnapshots {
        original: original.join(&name),
        candidate: candidate.join(name),
        original_closure: closure,
        store_root,
    })
}

pub(crate) struct PackagePreviewEvidence {
    pub(crate) original: String,
    pub(crate) candidate: String,
    candidate_snapshot: WorkspaceSnapshot,
}

impl PackagePreviewSnapshots {
    pub(crate) fn retain_pair(
        &self,
        frontend: &gc_obligations::CoreformFrontend,
        evidence: &gc_obligations::EvidenceStore,
        rewritten_paths: impl Iterator<Item = String>,
    ) -> Result<PackagePreviewEvidence, CliError> {
        let session = "self-optimize";
        let name = package_manifest_name(&self.candidate)?;
        let parent = self.candidate.parent().ok_or_else(|| {
            session_error(
                "session/path-invalid",
                "candidate manifest has no parent",
                session,
            )
        })?;
        let candidate =
            storage::capture_package_closure(frontend, &self.store_root, parent, &name, session)?;
        let rewritten_paths: BTreeSet<_> = rewritten_paths.collect();
        validate_preview_delta(
            &self.store_root,
            &self.original_closure,
            &candidate,
            &name,
            &rewritten_paths,
        )?;
        let mut objects = BTreeMap::new();
        let mut retain = |snapshot: &WorkspaceSnapshot| -> Result<String, CliError> {
            let mut files = Vec::with_capacity(snapshot.files.len());
            for file in &snapshot.files {
                let content = match objects.entry(file.blob.clone()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let bytes = storage::read_object(
                            &self.store_root,
                            &file.blob,
                            file.bytes,
                            session,
                        )?;
                        entry.insert(evidence.put_bytes(&bytes).map_err(|error| {
                            session_error("session/store-write", error.to_string(), session)
                        })?)
                    }
                };
                files.push(json!({"path": file.path, "bytes": file.bytes, "blob": file.blob, "content": content}));
            }
            let descriptor = json_canonical_string(&json!({
                "kind": "genesis/package-preview-snapshot-v0.1",
                "manifest": name,
                "snapshot": snapshot.identity,
                "files": files,
            }));
            evidence
                .put_bytes(descriptor.as_bytes())
                .map_err(|error| session_error("session/store-write", error.to_string(), session))
        };
        Ok(PackagePreviewEvidence {
            original: retain(&self.original_closure.snapshot)?,
            candidate: retain(&candidate.snapshot)?,
            candidate_snapshot: candidate.snapshot,
        })
    }
}

fn package_apply_paths(pkg: &Path) -> Result<storage::SessionPaths, CliError> {
    let parent = pkg
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let live_root = gc_pkg::resolve_package_path(parent).map_err(|error| {
        session_error(
            "session/package-unavailable",
            error.to_string(),
            "self-optimize",
        )
    })?;
    let store_root = live_root.join(".genesis/agent-sessions");
    let transaction_root = store_root.join("transactions/self-optimize");
    Ok(storage::SessionPaths {
        live_root,
        store_root,
        state_path: transaction_root.join("session.json"),
        workspace_root: transaction_root.join("workspace"),
        transaction_root,
    })
}

pub(crate) fn recover_package_apply(pkg: &Path) -> Result<(), CliError> {
    let paths = package_apply_paths(pkg)?;
    ApplyWorkspace::acquire(&paths, "self-optimize")?.recover(&paths)?;
    Ok(())
}

impl PackagePreviewSnapshots {
    pub(crate) fn promote(
        &self,
        pkg: &Path,
        frontend: &gc_obligations::CoreformFrontend,
        approved: &PackagePreviewEvidence,
        approval: &str,
        evidence: &gc_obligations::EvidenceStore,
    ) -> Result<(), CliError> {
        let label = "self-optimize";
        let paths = package_apply_paths(pkg)?;
        let workspace = ApplyWorkspace::acquire(&paths, label)?;
        workspace.recover(&paths)?;
        let name = package_manifest_name(pkg)?;
        let capture_live = || {
            storage::capture_package_closure(
                frontend,
                &self.store_root,
                &paths.live_root,
                &name,
                label,
            )
        };
        let base = &self.original_closure.snapshot;
        if capture_live()?.snapshot.identity != base.identity {
            return Err(session_error(
                "session/stale-base",
                "live package changed after proposal capture",
                label,
            ));
        }
        let candidate = &approved.candidate_snapshot;
        for snapshot in [base, candidate] {
            workspace.import_snapshot(&self.store_root, snapshot)?;
        }
        let (report, observed) = evidence.observe_bytes(approval).map_err(|error| {
            session_error("session/snapshot-mismatch", error.to_string(), label)
        })?;
        if observed != approval {
            return Err(session_error(
                "session/snapshot-mismatch",
                "approval report identity changed",
                label,
            ));
        }
        let approval = workspace.import_approval(base, candidate, approval, &report)?;
        workspace.apply(
            &paths,
            base,
            candidate,
            ApplyAuthority::Proposal(&approval),
            || {
                if capture_live()?.snapshot.identity != candidate.identity {
                    return Err(session_error(
                        "session/apply-mismatch",
                        "live package bytes differ from the approved proposal",
                        label,
                    ));
                }
                Ok(())
            },
        )
    }
}

fn validate_preview_delta(
    store_root: &Path,
    original: &storage::PackageClosure,
    candidate: &storage::PackageClosure,
    root_manifest: &str,
    rewritten_paths: &BTreeSet<String>,
) -> Result<(), CliError> {
    let session = "self-optimize";
    let mismatch = |message| session_error("session/snapshot-mismatch", message, session);
    let base_files = &original.snapshot.files;
    let next_files = &candidate.snapshot.files;
    if original.manifests != candidate.manifests || base_files.len() != next_files.len() {
        return Err(mismatch(
            "proposal changed the package closure inventory".to_string(),
        ));
    }
    for (base, next) in base_files.iter().zip(next_files) {
        if base.path != next.path {
            return Err(mismatch(
                "proposal changed the package closure inventory".to_string(),
            ));
        }
        if base == next {
            continue;
        }
        if original.manifests.contains(&base.path) {
            let projection = |file: &SnapshotFile| -> Result<toml::Value, CliError> {
                let bytes = storage::read_object(store_root, &file.blob, file.bytes, session)?;
                let source =
                    std::str::from_utf8(&bytes).map_err(|error| mismatch(error.to_string()))?;
                let mut manifest: toml::Value = toml::from_str(source)
                    .map_err(|error: toml::de::Error| mismatch(error.to_string()))?;
                for key in ["modules", "dependencies"] {
                    if let Some(rows) = manifest.get_mut(key).and_then(toml::Value::as_array_mut) {
                        for row in rows.iter_mut().filter_map(toml::Value::as_table_mut) {
                            row.remove("hash");
                        }
                    }
                }
                if file.path == root_manifest
                    && let Some(obligations) = manifest
                        .get_mut("obligations")
                        .and_then(toml::Value::as_array_mut)
                {
                    obligations.retain(|obligation| {
                        obligation.as_str() != Some("core/obligation::translation-validation")
                    });
                }
                Ok(manifest)
            };
            if projection(base)? == projection(next)? {
                continue;
            }
        } else if rewritten_paths.contains(&base.path) {
            continue;
        }
        return Err(mismatch(format!(
            "proposal changed an undeclared input: {}",
            base.path
        )));
    }
    Ok(())
}
