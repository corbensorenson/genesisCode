//! Explicit v0.3 runtime value identity. Selecting a log profile is a separate decision.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, DefaultHasher};

use blake3::Hasher;

use crate::runtime_term_hash::{RuntimeTermHashLimits, measure_runtime_term_hash};
use crate::value::{ClosureData, CompiledClosureData};
use crate::{
    Contract, EffectProgram, EffectRequest, Env, EnvFrame, KernelError, KernelErrorKind, NativeFn,
    Shared, Term, Value, ValueMap, ValueVector,
};

mod effect;
mod profile;
mod scope;

pub use effect::RuntimeRequestHashes;
pub use profile::RuntimeHashProfile;

pub const RUNTIME_VALUE_HASH_PROFILE_ID: &str = "genesis/runtime-value-hash/v0.3";
const DOMAIN: &[u8] = b"GCvalue-v0.3\0value\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeValueHashLimits {
    pub max_nodes: u64,
    pub max_encoded_bytes: u64,
    pub max_pending_frames: usize,
}

struct Prepared {
    prefix: Vec<u8>,
    action: Action,
}

type BindingKey = (*const EnvFrame, *const u8);

enum Action {
    Data([u8; 32]),
    Seal(u64),
    Vector(Shared<ValueVector>),
    Map(Shared<ValueMap>),
    Closure(Shared<ClosureData>),
    CompiledClosure(Shared<CompiledClosureData>),
    Native(Shared<NativeFn>),
    Contract(Shared<Contract>),
    Request(Shared<EffectRequest>),
    UnboundCapture,
    LiveBinding(Env, String),
    ExitBinding(BindingKey),
}

struct ValueEncoder {
    digest: Hasher,
    limits: RuntimeValueHashLimits,
    nodes: u64,
    bytes: u64,
    pending: Vec<Prepared>,
    active_bindings: HashMap<BindingKey, usize, BuildHasherDefault<DefaultHasher>>,
}

/// Hash one value using bounded logical traversal and lossless term leaves.
pub fn runtime_value_hash(
    value: &Value,
    limits: RuntimeValueHashLimits,
) -> Result<[u8; 32], KernelError> {
    let mut encoder = ValueEncoder {
        digest: Hasher::new(),
        limits,
        nodes: 0,
        bytes: 0,
        pending: Vec::new(),
        active_bindings: HashMap::default(),
    };
    encoder.write(DOMAIN)?;
    encoder.schedule_value(value, Vec::new())?;
    while let Some(prepared) = encoder.pending.pop() {
        encoder.digest.update(&prepared.prefix);
        encoder.execute(prepared.action)?;
    }
    Ok(*encoder.digest.finalize().as_bytes())
}

fn charge(
    used: &mut u64,
    amount: u64,
    limit: u64,
    dimension: &'static str,
) -> Result<(), KernelError> {
    let observed = used.checked_add(amount).ok_or_else(|| {
        KernelError::new(
            KernelErrorKind::MemoryLimit,
            "runtime value hash counter overflow",
        )
    })?;
    if observed > limit {
        return Err(KernelError::memory_limit(dimension, observed, limit));
    }
    *used = observed;
    Ok(())
}

fn storage_error() -> KernelError {
    KernelError::new(
        KernelErrorKind::MemoryLimit,
        "runtime value hash allocation failed",
    )
}

impl ValueEncoder {
    fn node(&mut self) -> Result<(), KernelError> {
        charge(
            &mut self.nodes,
            1,
            self.limits.max_nodes,
            "runtime-hash-nodes",
        )
    }

    fn bytes(&mut self, additional: usize) -> Result<(), KernelError> {
        charge(
            &mut self.bytes,
            additional as u64,
            self.limits.max_encoded_bytes,
            "runtime-hash-bytes",
        )
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), KernelError> {
        self.bytes(bytes.len())?;
        self.digest.update(bytes);
        Ok(())
    }

    fn prefix(&mut self, target: &mut Vec<u8>, bytes: &[u8]) -> Result<(), KernelError> {
        self.bytes(bytes.len())?;
        target
            .try_reserve(bytes.len())
            .map_err(|_| storage_error())?;
        target.extend_from_slice(bytes);
        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), KernelError> {
        self.write(&(count as u64).to_le_bytes())
    }

    fn name(&mut self, name: &str) -> Result<(), KernelError> {
        self.count(name.len())?;
        self.write(name.as_bytes())
    }

    fn term(&mut self, term: &Term) -> Result<[u8; 32], KernelError> {
        let pending = self.pending.len();
        let measurement = measure_runtime_term_hash(
            term,
            RuntimeTermHashLimits {
                max_nodes: self.limits.max_nodes - self.nodes,
                max_encoded_bytes: self.limits.max_encoded_bytes - self.bytes,
                max_pending_frames: self.limits.max_pending_frames - pending,
            },
        )
        .map_err(|error| {
            let Some(resource) = &error.resource_limit else {
                return error;
            };
            let used = match resource.dimension {
                "runtime-hash-nodes" => self.nodes,
                "runtime-hash-bytes" => self.bytes,
                "runtime-hash-frames" => pending as u64,
                _ => return error,
            };
            KernelError::memory_limit(
                resource.dimension,
                resource.observed.saturating_add(used),
                resource.limit + used,
            )
        })?;
        self.nodes += measurement.nodes;
        self.bytes += measurement.bytes;
        Ok(measurement.digest)
    }

    fn check_pending(&self, additional: usize) -> Result<(), KernelError> {
        let count = self.pending.len().saturating_add(additional);
        if count > self.limits.max_pending_frames {
            return Err(KernelError::memory_limit(
                "runtime-hash-frames",
                count as u64,
                self.limits.max_pending_frames as u64,
            ));
        }
        Ok(())
    }

    fn push(&mut self, prefix: Vec<u8>, action: Action) -> Result<(), KernelError> {
        self.check_pending(1)?;
        self.pending.try_reserve(1).map_err(|_| storage_error())?;
        self.pending.push(Prepared { prefix, action });
        Ok(())
    }

    fn schedule_value(
        &mut self,
        mut value: &Value,
        mut prefix: Vec<u8>,
    ) -> Result<(), KernelError> {
        self.check_pending(1)?;
        // Boxed wrappers are linear, so they can be encoded while their source is borrowed.
        // Pending work owns only shallow shared handles, never a recursively cloned value.
        loop {
            self.node()?;
            let action = match value {
                Value::Data(term) => Action::Data(self.term(term)?),
                Value::Int(number) => Action::Data(self.term(&Term::Int((*number).into()))?),
                Value::Vector(items) => Action::Vector(items.clone()),
                Value::Map(entries) => Action::Map(entries.clone()),
                Value::Closure(closure) => Action::Closure(closure.clone()),
                Value::CompiledClosure(closure) => Action::CompiledClosure(closure.clone()),
                Value::SealToken(id) => Action::Seal(id.0),
                Value::NativeFn(native) => Action::Native(native.clone()),
                Value::Contract(contract) => Action::Contract(contract.clone()),
                Value::EffectRequest(request) => Action::Request(request.clone()),
                Value::Sealed { token, payload } => {
                    self.prefix(&mut prefix, &[5])?;
                    self.prefix(&mut prefix, &token.0.to_le_bytes())?;
                    value = payload;
                    continue;
                }
                Value::EffectProgram(program) => {
                    let (tag, next) = match program.as_ref() {
                        EffectProgram::Pure(result) => (8, result),
                        EffectProgram::Perform { request } => (9, request),
                    };
                    self.prefix(&mut prefix, &[tag])?;
                    value = next;
                    continue;
                }
            };
            return self.push(prefix, action);
        }
    }

    fn execute(&mut self, action: Action) -> Result<(), KernelError> {
        match action {
            Action::Data(hash) => {
                self.write(&[0])?;
                self.write(&hash)
            }
            Action::Vector(items) => {
                self.write(&[1])?;
                self.count(items.len())?;
                self.schedule_items(items.iter())
            }
            Action::Map(entries) => {
                self.write(&[2])?;
                self.count(entries.size())?;
                let first = self.pending.len();
                for (key, value) in entries.iter() {
                    let key = self.term(&key.0)?;
                    let mut prefix = Vec::new();
                    self.prefix(&mut prefix, &key)?;
                    self.schedule_value(value, prefix)?;
                }
                self.pending[first..].reverse();
                Ok(())
            }
            Action::Closure(closure) => self.closure(
                &closure.param,
                &closure.body,
                &closure.env,
                None,
                &closure.free_names,
            ),
            Action::CompiledClosure(closure) => self.closure(
                &closure.param,
                &closure.body,
                &closure.env,
                closure.compiled_env.as_ref(),
                &closure.free_names,
            ),
            Action::Seal(id) => {
                self.write(&[4])?;
                self.write(&id.to_le_bytes())
            }
            Action::Native(native) => {
                self.write(&[6])?;
                self.name(native.name)?;
                self.count(native.arity)?;
                self.count(native.collected.len())?;
                self.schedule_items(native.collected.iter())
            }
            Action::Contract(contract) => self.contract(&contract),
            Action::Request(request) => {
                self.write(&[10])?;
                self.name(&request.op)?;
                let payload = self.term(&request.payload)?;
                self.write(&payload)?;
                self.schedule_value(&request.k, Vec::new())
            }
            Action::UnboundCapture => self.write(&[0]),
            Action::LiveBinding(env, name) => self.live_binding(&env, &name),
            Action::ExitBinding(key) => {
                self.active_bindings.remove(&key);
                Ok(())
            }
        }
    }

    fn schedule_items<'a>(
        &mut self,
        items: impl Iterator<Item = &'a Value>,
    ) -> Result<(), KernelError> {
        let first = self.pending.len();
        for value in items {
            self.schedule_value(value, Vec::new())?;
        }
        self.pending[first..].reverse();
        Ok(())
    }

    fn contract(&mut self, contract: &Contract) -> Result<(), KernelError> {
        self.write(&[7, u8::from(contract.proto.is_some())])?;
        self.write(&contract.shape_id)?;
        self.write(&contract.contract_id)?;
        self.count(contract.overrides.len())?;
        let first = self.pending.len();
        self.schedule_value(&contract.handler, Vec::new())?;
        self.schedule_value(&contract.meta, Vec::new())?;
        if let Some(proto) = &contract.proto {
            self.node()?;
            self.push(Vec::new(), Action::Contract(proto.clone()))?;
        }
        for (name, value) in &contract.overrides {
            self.schedule_named(name, value)?;
        }
        self.pending[first..].reverse();
        Ok(())
    }

    fn schedule_named(&mut self, name: &str, value: &Value) -> Result<(), KernelError> {
        let prefix = self.name_prefix(name)?;
        self.schedule_value(value, prefix)
    }

    fn name_prefix(&mut self, name: &str) -> Result<Vec<u8>, KernelError> {
        let mut prefix = Vec::new();
        self.prefix(&mut prefix, &(name.len() as u64).to_le_bytes())?;
        self.prefix(&mut prefix, name.as_bytes())?;
        Ok(prefix)
    }
}

#[cfg(test)]
mod tests;
