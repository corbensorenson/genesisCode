mod commit_authority;
mod error;
mod gc_authority;
mod lock;
mod log;
mod pkg_lock_read_authority;
mod pkg_lock_write_authority;
mod pkg_package_manifest_authority;
mod pkg_resolution_identity_authority;
mod policy;
mod refs;
mod refs_authority;
mod replay_authority;
#[cfg(not(target_os = "wasi"))]
mod rooted_fs;
#[cfg(target_os = "wasi")]
#[path = "rooted_fs_wasi.rs"]
mod rooted_fs;
mod runner;
mod runner_browser_host;
mod runner_editor_host;
mod runner_ffi_schema;
mod runner_gc_payload;
mod runner_gfx_host;
mod runner_gpk_payload;
mod runner_gpu_backend_policy;
mod runner_gpu_device_backend;
mod runner_gpu_host;
pub(crate) mod runner_host_bridge;
mod runner_io_ops;
mod runner_pkg_payload;
mod runner_plugin_schema;
mod runner_process_control;
mod runner_refs_ops;
mod runner_store_ops;
mod runner_sync_payload;
mod runner_task;
mod runner_task_exec;
mod runner_timeout;
mod runner_vcs_payload;
mod runner_xr_host;
mod store;
mod store_authority;

pub use crate::commit_authority::{CommitAuthority, CommitAuthorityError};
pub use crate::error::EffectsError;
pub use crate::log::{
    Decision, EffectLog, EffectLogEntry, GCLOG_CURRENT_VERSION, GCLOG_LEGACY_VERSION,
    GCLOG_PROFILE_ID, GCLOG_V3_VERSION, GCLOG_V4_VERSION, LoggedResp,
    runtime_hash_profile_for_log_version,
};
pub use crate::policy::{CapsPolicy, OpPolicy};
pub use crate::refs::{RefEntry, RefsDb, SetResult};
#[cfg(not(target_os = "wasi"))]
pub use crate::rooted_fs::WorkspaceDocuments;
pub use crate::runner::{RunResult, migrate_effect_log, replay_with_selfhost_authority, run};
#[cfg(any(test, feature = "parity-oracle"))]
pub use crate::runner::{replay, replay_with_store};
pub use crate::store::ArtifactStore;

#[cfg(not(target_os = "wasi"))]
pub(crate) fn platform_process_id() -> u32 {
    std::process::id()
}

#[cfg(target_os = "wasi")]
pub(crate) fn platform_process_id() -> u32 {
    0
}

pub fn set_force_wasi_remote_profile(enabled: bool) {
    runner::set_force_wasi_remote_profile(enabled);
}

/// Tighten the effect-operation ceiling for an isolated agent-session worker.
///
/// `None` clears the session ceiling. Capability policy remains authoritative;
/// when both limits exist, the lower limit wins.
pub fn set_session_effect_ceiling(limit: Option<u64>) {
    runner::set_session_effect_ceiling(limit);
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
#[path = "rooted_fs_wasi.rs"]
mod wasi_rooted_descriptor_controls;
