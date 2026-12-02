use std::path::Path;

use gc_kernel::{Apply, EffectProgram, EvalCtx, RuntimeHashProfile, Value};
use gc_prelude::SelfhostBootstrapMode;

use super::RunResult;
use super::runner_replay_authority::{ReplayInputs, replay_observing};
use super::runner_response_budget::unseal_effect_request;
use crate::error::EffectsError;
use crate::log::{EffectLog, GCLOG_CURRENT_VERSION, GCLOG_V3_VERSION, GCLOG_V4_VERSION};
use crate::store::ArtifactStore;

/// Verify an archived version 3 or 4 log while executing the same program under current identity.
/// Reuse only responses from accepted source entries. No effect is dispatched by migration.
pub fn migrate_effect_log(
    source: (&mut EvalCtx, Value),
    destination: (&mut EvalCtx, Value),
    log: &EffectLog,
    store: Option<&ArtifactStore>,
    expected_program_hash: [u8; 32],
    bootstrap_mode: SelfhostBootstrapMode,
    artifact: Option<&Path>,
) -> Result<RunResult, EffectsError> {
    if !matches!(log.version, GCLOG_V3_VERSION | GCLOG_V4_VERSION) {
        return Err(migration_mismatch(
            "expected an archived version 3 or 4 log",
        ));
    }
    let (source_ctx, source_program) = source;
    let (current_ctx, mut current_program) = destination;
    let profile = current_ctx.runtime_hash_profile();
    if profile != RuntimeHashProfile::CURRENT {
        return Err(migration_mismatch(
            "destination must use the current identity profile",
        ));
    }
    let source_tokens = source_ctx.protocol.ok_or(EffectsError::MissingProtocol)?;
    let current_tokens = current_ctx.protocol.ok_or(EffectsError::MissingProtocol)?;
    if source_tokens.error != current_tokens.error {
        return Err(migration_mismatch(
            "source and destination response seals differ",
        ));
    }
    let mut entries = Vec::with_capacity(log.entries.len());
    let value = replay_observing(
        source_ctx,
        source_program,
        log,
        ReplayInputs {
            store,
            expected_program_hash,
            bootstrap_mode,
            artifact,
        },
        |source_request, entry, response| {
            let Value::EffectProgram(current) = &current_program else {
                return Err(migration_mismatch(
                    "destination ended before a recorded effect",
                ));
            };
            let EffectProgram::Perform { request } = current.as_ref() else {
                return Err(migration_mismatch(
                    "destination ended before a recorded effect",
                ));
            };
            let current_request = unseal_effect_request(request, current_tokens.effect)?;
            if source_request.op != current_request.op
                || source_request.payload != current_request.payload
            {
                return Err(migration_mismatch(
                    "destination effect operation or payload differs",
                ));
            }
            let hashes = profile.hash_request(current_request)?;
            let response_hash = profile.hash_value(response)?;
            let next = (*current_request.k)
                .clone()
                .apply(current_ctx, response.clone())?;
            current_program = match next {
                Value::EffectProgram(_) => next,
                other => Value::EffectProgram(Box::new(EffectProgram::Pure(Box::new(other)))),
            };

            let mut migrated = entry.clone();
            migrated.payload_h = hashes.payload;
            migrated.cont_h = hashes.continuation;
            migrated.req_h = hashes.request;
            migrated.resp_h = response_hash;
            entries.push(migrated);
            Ok(())
        },
    )?;
    let Value::EffectProgram(current) = current_program else {
        return Err(migration_mismatch(
            "destination result is not an effect program",
        ));
    };
    let EffectProgram::Pure(current_value) = current.as_ref() else {
        return Err(migration_mismatch(
            "destination requires an unrecorded effect",
        ));
    };
    let (Some(source_data), Some(current_data)) =
        (value.to_plain_term(), current_value.to_plain_term())
    else {
        return Err(migration_mismatch(
            "migration requires a plain CoreForm result",
        ));
    };
    if source_data != current_data {
        return Err(migration_mismatch(
            "destination result differs from the verified source",
        ));
    }

    Ok(RunResult {
        value,
        log: EffectLog {
            version: GCLOG_CURRENT_VERSION,
            program_hash: log.program_hash,
            toolchain: log.toolchain.clone(),
            entries,
        },
    })
}

fn migration_mismatch(reason: &str) -> EffectsError {
    EffectsError::ReplayMismatch(format!("log migration: {reason}"))
}
