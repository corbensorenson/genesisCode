use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};

use fs2::FileExt;
use gc_effects::WorkspaceDocuments;
use serde::{Deserialize, Serialize};

use super::model::{SessionRecord, SessionStatus, SnapshotFile, WorkspaceSnapshot};
use super::storage::{SessionPaths, blob_identity, load_snapshot, load_state, read_object};
use super::*;

const LOCK: &str = "apply.lock";
const LOCK_MARKER: &[u8] = b"genesis/agent-session-apply-lock-v0.2\n";
const JOURNAL: &str = "apply.journal.json";
const STAGE: &str = "apply.stage";
const JOURNAL_SCHEMA: &str = "genesis/agent-session-apply-journal-v0.1";
const JOURNAL_LIMIT: u64 = 4096;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: String,
    base: String,
    candidate: String,
    owner: Option<String>,
    approval: Option<String>,
    committed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProposalApproval {
    base: String,
    candidate: String,
    report_hash: String,
    report: String,
}

pub(super) struct ApplyWorkspace {
    _lock: File,
    root: WorkspaceDocuments,
    store: WorkspaceDocuments,
    label: String,
}

impl SessionPaths {
    fn for_session(&self, session: &str) -> Self {
        let transaction_root = self.store_root.join("transactions").join(session);
        Self {
            live_root: self.live_root.clone(),
            store_root: self.store_root.clone(),
            state_path: transaction_root.join("session.json"),
            workspace_root: transaction_root.join("workspace"),
            transaction_root,
        }
    }
}

fn sync_snapshot_objects(
    store: &WorkspaceDocuments,
    base: &WorkspaceSnapshot,
    candidate: &WorkspaceSnapshot,
    session: &str,
) -> Result<(), CliError> {
    let failed = |error| {
        session_error(
            "session/store-write",
            format!("cannot flush apply snapshot: {error}"),
            session,
        )
    };
    let objects: BTreeSet<_> = base
        .files
        .iter()
        .chain(&candidate.files)
        .map(|file| &file.blob)
        .collect();
    for blob in objects {
        store
            .open_file(&format!("objects/{blob}"), false)
            .and_then(|file| file.sync_all())
            .map_err(failed)?;
    }
    for identity in [&base.identity, &candidate.identity] {
        store
            .open_file(&format!("snapshots/{identity}.json"), false)
            .and_then(|file| file.sync_all())
            .map_err(failed)?;
    }
    for directory in ["objects", "snapshots", ""] {
        store.sync_directory(directory).map_err(failed)?;
    }
    Ok(())
}

impl ApplyWorkspace {
    pub(super) fn acquire(paths: &SessionPaths, label: &str) -> Result<Self, CliError> {
        let failed =
            |error| session_error("session/lock-failed", format!("apply lock: {error}"), label);
        let root = WorkspaceDocuments::open(&paths.live_root).map_err(failed)?;
        let store = root
            .directory(".genesis/agent-sessions", true)
            .map_err(failed)?;
        let mut file = match store.open_file(LOCK, true) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Publish a complete marker before any reader can treat it as a
                // kernel-owned lock. An older create-new writer sees an occupied entry.
                let marker = format!("apply-lock-marker-{}", crate::platform_process_id());
                store.remove_file(&marker).map_err(failed)?;
                store.create_file(&marker, LOCK_MARKER).map_err(failed)?;
                let linked = store.link_file(&marker, LOCK);
                store.remove_file(&marker).map_err(failed)?;
                if let Err(error) = linked
                    && error.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(failed(error));
                }
                store.open_file(LOCK, true).map_err(failed)?
            }
            Err(error) => return Err(failed(error)),
        };
        let mut marker = Vec::new();
        (&mut file)
            .take(LOCK_MARKER.len() as u64 + 1)
            .read_to_end(&mut marker)
            .map_err(failed)?;
        if marker != LOCK_MARKER {
            return Err(session_error(
                "session/legacy-apply-lock",
                "the workspace contains a legacy apply lock with no recoverable journal",
                label,
            ));
        }
        if let Err(error) = FileExt::try_lock_exclusive(&file) {
            return Err(
                if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                    session_error(
                        "session/apply-busy",
                        "another apply owns the workspace",
                        label,
                    )
                } else {
                    failed(error)
                },
            );
        }
        Ok(Self {
            _lock: file,
            root,
            store,
            label: label.to_owned(),
        })
    }

    fn session_error(&self, code: &'static str, message: impl Into<String>) -> CliError {
        session_error(code, message, &self.label)
    }

    fn persist(&self, target: &str, bytes: &[u8]) -> Result<(), CliError> {
        self.store
            .remove_file(STAGE)
            .and_then(|()| self.store.create_file(STAGE, bytes))
            .and_then(|()| self.store.rename_file(STAGE, &self.store, target))
            .map_err(|error| self.session_error("session/journal-write", error.to_string()))
    }

    fn persist_journal(&self, journal: &Journal) -> Result<(), CliError> {
        let bytes = serde_json::to_vec(journal)
            .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?;
        self.persist(JOURNAL, &bytes)
    }

    fn read_journal(&self) -> Result<Option<Journal>, CliError> {
        let invalid =
            |error: io::Error| self.session_error("session/journal-invalid", error.to_string());
        let file = match self.store.open_file(JOURNAL, false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(invalid(error)),
        };
        let mut bytes = Vec::new();
        file.take(JOURNAL_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(invalid)?;
        if bytes.len() as u64 > JOURNAL_LIMIT {
            return Err(self.session_error(
                "session/journal-invalid",
                "apply journal exceeds its size limit",
            ));
        }
        let journal: Journal = serde_json::from_slice(&bytes)
            .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?;
        if journal.schema != JOURNAL_SCHEMA
            || !is_hex64(&journal.base)
            || !is_hex64(&journal.candidate)
            || journal.owner.is_some() == journal.approval.is_some()
        {
            return Err(
                self.session_error("session/journal-invalid", "invalid apply journal identity")
            );
        }
        Ok(Some(journal))
    }

    pub(super) fn recover(&self, paths: &SessionPaths) -> Result<Option<String>, CliError> {
        let Some(journal) = self.read_journal()? else {
            self.store
                .remove_file(STAGE)
                .map_err(|error| self.session_error("session/journal-write", error.to_string()))?;
            return Ok(None);
        };
        let base = load_snapshot(paths, &journal.base, &self.label)?;
        let candidate = load_snapshot(paths, &journal.candidate, &self.label)?;
        if let Some(owner) = &journal.owner {
            storage::validate_session_id(owner)?;
            let state = load_state(&paths.for_session(owner), owner)?;
            validate_owner(&state, &journal)
                .map_err(|message| self.session_error("session/journal-invalid", message))?;
        }
        if let Some(approval) = &journal.approval {
            self.verify_approval(approval, &base, &candidate)?;
        }
        if journal.committed {
            self.finalize_state(paths, &journal)?;
        } else {
            let delta = snapshot_delta(&base, &candidate);
            self.reconcile(paths, &delta, false, true)?;
        }
        self.clear_journal()?;
        Ok(if journal.committed {
            journal.owner
        } else {
            None
        })
    }

    fn clear_journal(&self) -> Result<(), CliError> {
        self.store
            .remove_file(STAGE)
            .and_then(|()| self.store.remove_file(JOURNAL))
            .map_err(|error| self.session_error("session/journal-write", error.to_string()))
    }

    fn finalize_state(&self, paths: &SessionPaths, journal: &Journal) -> Result<(), CliError> {
        let Some(owner) = &journal.owner else {
            return Ok(());
        };
        storage::validate_session_id(owner)?;
        let mut state = load_state(&paths.for_session(owner), owner)?;
        validate_owner(&state, journal)
            .map_err(|message| self.session_error("session/journal-invalid", message))?;
        state.status = SessionStatus::Applied;
        let bytes = serde_json::to_vec(&state)
            .map_err(|error| self.session_error("session/state-invalid", error.to_string()))?;
        self.persist(&format!("transactions/{owner}/session.json"), &bytes)
    }

    pub(super) fn import_snapshot(
        &self,
        source: &Path,
        snapshot: &WorkspaceSnapshot,
    ) -> Result<(), CliError> {
        let store_error =
            |error: io::Error| self.session_error("session/store-write", error.to_string());
        let objects = self.store.directory("objects", true).map_err(store_error)?;
        self.store
            .directory("snapshots", true)
            .map_err(store_error)?;
        for file in &snapshot.files {
            let bytes = read_object(source, &file.blob, file.bytes, &self.label)?;
            match objects.open_file(&file.blob, false) {
                Ok(existing) => {
                    let mut observed = Vec::new();
                    existing
                        .take(file.bytes + 1)
                        .read_to_end(&mut observed)
                        .map_err(store_error)?;
                    if observed != bytes {
                        return Err(self.session_error(
                            "session/snapshot-mismatch",
                            "stored object differs from proposal",
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.persist(&format!("objects/{}", file.blob), &bytes)?;
                }
                Err(error) => return Err(store_error(error)),
            }
        }
        let bytes = serde_json::to_vec(snapshot)
            .map_err(|error| self.session_error("session/state-invalid", error.to_string()))?;
        self.persist(&format!("snapshots/{}.json", snapshot.identity), &bytes)
    }

    pub(super) fn import_approval(
        &self,
        base: &WorkspaceSnapshot,
        candidate: &WorkspaceSnapshot,
        report_hash: &str,
        report: &[u8],
    ) -> Result<String, CliError> {
        let data = ProposalApproval {
            base: base.identity.clone(),
            candidate: candidate.identity.clone(),
            report_hash: report_hash.to_owned(),
            report: std::str::from_utf8(report)
                .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?
                .to_owned(),
        };
        let bytes = serde_json::to_vec(&data)
            .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?;
        let id = blake3::hash(&bytes).to_hex().to_string();
        self.store
            .directory("approvals", true)
            .map_err(|error| self.session_error("session/journal-write", error.to_string()))?;
        self.persist(&format!("approvals/{id}.json"), &bytes)?;
        Ok(id)
    }

    fn verify_approval(
        &self,
        id: &str,
        base: &WorkspaceSnapshot,
        candidate: &WorkspaceSnapshot,
    ) -> Result<(), CliError> {
        let invalid = || {
            self.session_error(
                "session/journal-invalid",
                "approval does not match the journal snapshot pair",
            )
        };
        if !is_hex64(id) {
            return Err(invalid());
        }
        // Report size is bounded by the admitted snapshot inventory. Leave room
        // for escaped diagnostics and the serialized rewrite rows.
        const APPROVAL_LIMIT: u64 = 32 * 1024 * 1024;
        let file = self
            .store
            .open_file(&format!("approvals/{id}.json"), false)
            .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?;
        let mut bytes = Vec::new();
        file.take(APPROVAL_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| self.session_error("session/journal-invalid", error.to_string()))?;
        if bytes.len() as u64 > APPROVAL_LIMIT || blake3::hash(&bytes).to_hex().as_str() != id {
            return Err(invalid());
        }
        let approval: ProposalApproval = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if approval.base != base.identity
            || approval.candidate != candidate.identity
            || blake3::hash(approval.report.as_bytes()).to_hex().as_str() != approval.report_hash
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn apply(
        &self,
        paths: &SessionPaths,
        base: &WorkspaceSnapshot,
        candidate: &WorkspaceSnapshot,
        authority: ApplyAuthority<'_>,
        verify: impl FnOnce() -> Result<(), CliError>,
    ) -> Result<(), CliError> {
        let mut journal = Journal {
            schema: JOURNAL_SCHEMA.to_owned(),
            base: base.identity.clone(),
            candidate: candidate.identity.clone(),
            owner: match authority {
                ApplyAuthority::Session(state) => Some(state.session.clone()),
                ApplyAuthority::Proposal(_) => None,
            },
            approval: match authority {
                ApplyAuthority::Session(_) => None,
                ApplyAuthority::Proposal(id) => Some(id.to_owned()),
            },
            committed: false,
        };
        match authority {
            ApplyAuthority::Session(state) => validate_owner(state, &journal)
                .map_err(|message| self.session_error("session/unverified", message))?,
            ApplyAuthority::Proposal(id) => self.verify_approval(id, base, candidate)?,
        }
        let delta = snapshot_delta(base, candidate);
        self.verify_delta(paths, &delta, true, false)?;
        sync_snapshot_objects(&self.store, base, candidate, &self.label)?;
        self.persist_journal(&journal)?;
        if let Err(error) = self
            .reconcile(paths, &delta, true, false)
            .and_then(|()| verify())
        {
            self.reconcile(paths, &delta, false, true)?;
            self.clear_journal()?;
            return Err(error);
        }
        journal.committed = true;
        self.persist_journal(&journal)?;
        self.finalize_state(paths, &journal)?;
        self.clear_journal()
    }

    fn matches(
        &self,
        path: &str,
        records: [Option<&SnapshotFile>; 2],
    ) -> Result<[bool; 2], CliError> {
        let file = match self.root.open_file(path, false) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(self.session_error(
                    "session/apply-conflict",
                    format!("cannot read {path}: {error}"),
                ));
            }
        };
        let Some(file) = file else {
            return Ok(records.map(|item| item.is_none()));
        };
        let failure = |error: io::Error| {
            self.session_error(
                "session/apply-conflict",
                format!("cannot read {path}: {error}"),
            )
        };
        let actual = file.metadata().map_err(failure)?.len();
        if !records.iter().flatten().any(|entry| entry.bytes == actual) {
            return Ok([false, false]);
        }
        let mut bytes = Vec::new();
        file.take(actual + 1)
            .read_to_end(&mut bytes)
            .map_err(failure)?;
        let actual = blob_identity(&bytes);
        Ok(records.map(|entry| {
            entry.is_some_and(|entry| entry.blob == actual && entry.bytes == bytes.len() as u64)
        }))
    }

    fn verify_delta(
        &self,
        paths: &SessionPaths,
        delta: &BTreeMap<&str, [Option<&SnapshotFile>; 2]>,
        forward: bool,
        recovery: bool,
    ) -> Result<(), CliError> {
        let expected = usize::from(!forward);
        for (&path, [base, next]) in delta {
            if path
                .split('/')
                .next()
                .is_some_and(|component| component.eq_ignore_ascii_case(".genesis"))
            {
                return Err(self.session_error(
                    "session/snapshot-mismatch",
                    "apply cannot modify transaction metadata",
                ));
            }
            let actual = self.matches(path, [*base, *next])?;
            if !(actual[expected] || recovery && actual[1 - expected]) {
                return Err(self.session_error(
                    "session/apply-conflict",
                    format!("workspace edit conflicts at {path}"),
                ));
            }
            for file in [base, next].into_iter().flatten() {
                storage::read_object(&paths.store_root, &file.blob, file.bytes, &self.label)?;
            }
        }
        Ok(())
    }

    fn reconcile(
        &self,
        paths: &SessionPaths,
        delta: &BTreeMap<&str, [Option<&SnapshotFile>; 2]>,
        forward: bool,
        recovery: bool,
    ) -> Result<(), CliError> {
        if recovery {
            self.verify_delta(paths, delta, forward, true)?;
        }
        let target = usize::from(forward);
        for (&path, versions) in delta {
            let actual = self.matches(path, *versions)?;
            if recovery && actual[target] {
                continue;
            }
            if !actual[1 - target] {
                return Err(self.session_error(
                    "session/apply-conflict",
                    format!("workspace edit conflicts at {path}"),
                ));
            }
            match versions[target] {
                Some(file) => {
                    let bytes =
                        read_object(&paths.store_root, &file.blob, file.bytes, &self.label)?;
                    self.store
                        .remove_file(STAGE)
                        .and_then(|()| self.store.create_file(STAGE, &bytes))
                        .and_then(|()| {
                            let still_admitted = self
                                .matches(path, *versions)
                                .map_err(|error| io::Error::other(error.json.message))?[1 - target];
                            if !still_admitted {
                                return Err(io::Error::other("target changed before replacement"));
                            }
                            self.store.rename_file(STAGE, &self.root, path)
                        })
                }
                None => self.root.remove_file(path),
            }
            .map_err(|error| {
                self.session_error("session/apply-failed", format!("{path}: {error}"))
            })?;
        }
        Ok(())
    }
}

fn validate_owner(state: &SessionRecord, journal: &Journal) -> Result<(), &'static str> {
    if state.status == SessionStatus::Aborted
        || state.base_snapshot != journal.base
        || state.current_snapshot != journal.candidate
        || !state
            .verification
            .as_ref()
            .is_some_and(|record| record.snapshot == journal.candidate && record.obligations_ok)
    {
        return Err("the journal no longer matches the verified session");
    }
    Ok(())
}

fn snapshot_delta<'a>(
    base: &'a WorkspaceSnapshot,
    candidate: &'a WorkspaceSnapshot,
) -> BTreeMap<&'a str, [Option<&'a SnapshotFile>; 2]> {
    let mut delta = BTreeMap::new();
    for (side, snapshot) in [base, candidate].into_iter().enumerate() {
        for file in &snapshot.files {
            delta.entry(file.path.as_str()).or_insert([None, None])[side] = Some(file);
        }
    }
    delta.retain(|_, [before, after]| before != after);
    delta
}
