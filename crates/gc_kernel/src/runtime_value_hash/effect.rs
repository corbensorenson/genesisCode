use blake3::Hasher;
use gc_coreform::HASH_DOMAIN_PREFIX;

use super::RuntimeHashProfile;
use crate::{EffectRequest, KernelError};

pub struct RuntimeRequestHashes {
    pub payload: [u8; 32],
    pub continuation: [u8; 32],
    pub request: [u8; 32],
}

impl RuntimeHashProfile {
    /// Bind one effect request using the identity profile selected for evaluation.
    pub fn hash_request(
        self,
        request: &EffectRequest,
    ) -> Result<RuntimeRequestHashes, KernelError> {
        let mut hasher = Hasher::new();
        match self {
            Self::LegacyV02 => {
                hasher.update(HASH_DOMAIN_PREFIX);
                hasher.update(b"effect-req\0");
                hasher.update(request.op.as_bytes());
                hasher.update(b"\0");
            }
            Self::StructuralV03(limits) => {
                const DOMAIN: &[u8] = b"GCvalue-v0.3\0effect-req\0";
                let op_bytes = request.op.len() as u64;
                let encoded_bytes = op_bytes.saturating_add((DOMAIN.len() + 8 + 64) as u64);
                if encoded_bytes > limits.max_encoded_bytes {
                    return Err(KernelError::memory_limit(
                        "runtime-hash-bytes",
                        encoded_bytes,
                        limits.max_encoded_bytes,
                    ));
                }
                hasher.update(DOMAIN);
                hasher.update(&op_bytes.to_le_bytes());
                hasher.update(request.op.as_bytes());
            }
        }
        let payload = self.hash_term(&request.payload)?;
        let continuation = self.hash_value(&request.k)?;
        hasher.update(&payload);
        hasher.update(&continuation);
        Ok(RuntimeRequestHashes {
            payload,
            continuation,
            request: *hasher.finalize().as_bytes(),
        })
    }
}
