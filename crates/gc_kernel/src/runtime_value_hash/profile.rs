use gc_coreform::HASH_DOMAIN_PREFIX;

use super::{LOG_LIMITS, RuntimeValueHashLimits, runtime_value_graph_hash, runtime_value_hash};
use crate::{
    EvalCtx, KernelError, RuntimeTermHashLimits, Term, Value, runtime_term_hash, value_hash,
};

/// Selects the identity semantics for a runtime evaluation and its effect log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeHashProfile {
    LegacyV02,
    StructuralV03(RuntimeValueHashLimits),
    StructuralV04(RuntimeValueHashLimits),
}

impl RuntimeHashProfile {
    pub const V03: Self = Self::StructuralV03(LOG_LIMITS);
    pub const CURRENT: Self = Self::StructuralV04(LOG_LIMITS);

    pub fn domain_prefix(self) -> &'static [u8] {
        match self {
            Self::LegacyV02 => HASH_DOMAIN_PREFIX,
            Self::StructuralV03(_) => b"GCvalue-v0.3\0",
            Self::StructuralV04(_) => b"GCvalue-v0.4\0",
        }
    }

    pub fn hash_value(self, value: &Value) -> Result<[u8; 32], KernelError> {
        match self {
            Self::LegacyV02 => Ok(value_hash(value)),
            Self::StructuralV03(limits) => runtime_value_hash(value, limits),
            Self::StructuralV04(limits) => runtime_value_graph_hash(value, limits),
        }
    }

    pub fn hash_term(self, term: &Term) -> Result<[u8; 32], KernelError> {
        match self {
            Self::LegacyV02 => Ok(gc_coreform::hash_term(term)),
            Self::StructuralV03(limits) | Self::StructuralV04(limits) => runtime_term_hash(
                term,
                RuntimeTermHashLimits {
                    max_nodes: limits.max_nodes,
                    max_encoded_bytes: limits.max_encoded_bytes,
                    max_pending_frames: limits.max_pending_frames,
                },
            ),
        }
    }
}

impl Default for RuntimeHashProfile {
    fn default() -> Self {
        Self::CURRENT
    }
}

impl EvalCtx {
    pub fn runtime_hash_profile(&self) -> RuntimeHashProfile {
        self.runtime_hash_profile
    }

    /// Choose a session profile before evaluating its program or continuations.
    pub fn set_runtime_hash_profile(&mut self, profile: RuntimeHashProfile) {
        self.runtime_hash_profile = profile;
    }
}
