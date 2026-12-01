use super::model::WorkspaceSnapshot;
use super::storage::SessionPaths;
use super::*;

pub(super) struct ApplyWorkspace(std::convert::Infallible);

impl ApplyWorkspace {
    pub(super) fn acquire(_paths: &SessionPaths, session: &str) -> Result<Self, CliError> {
        Err(session_error(
            "session/apply-unsupported",
            "this host cannot provide a process-owned workspace apply lock",
            session,
        ))
    }

    pub(super) fn recover(&self, _paths: &SessionPaths) -> Result<Option<String>, CliError> {
        match self.0 {}
    }

    pub(super) fn import_snapshot(
        &self,
        _source: &Path,
        _snapshot: &WorkspaceSnapshot,
    ) -> Result<(), CliError> {
        match self.0 {}
    }

    pub(super) fn import_approval(
        &self,
        _base: &WorkspaceSnapshot,
        _candidate: &WorkspaceSnapshot,
        _report_hash: &str,
        _report: &[u8],
    ) -> Result<String, CliError> {
        match self.0 {}
    }

    pub(super) fn apply(
        &self,
        _paths: &SessionPaths,
        _base: &WorkspaceSnapshot,
        _candidate: &WorkspaceSnapshot,
        _authority: ApplyAuthority<'_>,
        _verify: impl FnOnce() -> Result<(), CliError>,
    ) -> Result<(), CliError> {
        match self.0 {}
    }
}
