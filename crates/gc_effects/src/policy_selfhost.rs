use std::path::{Path, PathBuf};

use gc_prelude::SelfhostBootstrapMode;

use super::{CapsPolicy, EffectsError, policy_authority, policy_transport};

#[derive(Debug, Clone)]
pub(crate) struct SelfhostAuthorityConfig {
    pub(crate) bootstrap_mode: SelfhostBootstrapMode,
    pub(crate) artifact: Option<PathBuf>,
}

impl CapsPolicy {
    /// Load a policy for an explicitly selected Rust parity run.
    /// Merely compiling the oracle does not select it for other policies.
    pub fn load_for_parity_oracle(path: &Path) -> Result<Self, EffectsError> {
        let mut policy = Self::load(path)?;
        policy.store_parity_oracle = cfg!(feature = "parity-oracle");
        Ok(policy)
    }

    pub fn from_toml_str_with_selfhost_authority(
        source: &str,
        bootstrap_mode: SelfhostBootstrapMode,
        artifact: Option<&Path>,
    ) -> Result<Self, EffectsError> {
        let mut policy = policy_transport::decode_selfhost_transport(source)?;
        policy_authority::authorize_policy(source, &mut policy, bootstrap_mode, artifact)?;
        policy.selfhost_authority = Some(SelfhostAuthorityConfig {
            bootstrap_mode,
            artifact: artifact.map(Path::to_path_buf),
        });
        Ok(policy)
    }

    pub(crate) fn selfhost_authority_config(&self) -> Option<&SelfhostAuthorityConfig> {
        self.selfhost_authority.as_ref()
    }
}
