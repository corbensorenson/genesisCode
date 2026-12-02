use super::*;

pub(super) fn cmd_eval(
    cli: &Cli,
    file: &PathBuf,
    engine: Option<FmtEngine>,
    stage1_pipeline: bool,
    stage1_gate: bool,
    stage2_gate: bool,
) -> Result<CmdOut, CliError> {
    let engine = resolved_engine(cli, "eval", engine)?;
    let src = std::fs::read_to_string(file)
        .with_context(|| format!("read {}", file.display()))
        .map_err(|e| cli_err(EX_IO, "io/read", format!("{e}")))?;

    let (mut ctx, mut env, forms) = match engine {
        #[cfg(feature = "parity-harness")]
        FmtEngine::Rust => {
            let forms = parse_module(&src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/coreform",
                    e.to_string(),
                    structured_failures::parser_context("eval/parse", file, &src, &e),
                )
            })?;
            let forms = canonicalize_module(forms)
                .map_err(|e| cli_err(EX_PARSE, "canon/coreform", e.to_string()))?;

            let mut ctx = mk_ctx(cli);
            let prelude = build_prelude(&mut ctx);
            (ctx, prelude.env, forms)
        }
        FmtEngine::Selfhost => {
            // Parse/canonicalize with selfhost bindings loaded, then evaluate in a fresh
            // prelude-only env so closure/request hashing matches the rust frontend path.
            let mut parse_ctx = EvalCtx::with_step_limit(None);
            parse_ctx.set_mem_limits(resolved_mem_limits(cli));
            let prelude = build_prelude(&mut parse_ctx);
            let mut parse_env = prelude.env;
            load_runtime_selfhost_toolchain(cli, &mut parse_ctx, &mut parse_env)?;

            parse_ctx.steps = 0;
            parse_ctx.step_limit = None;
            let forms = selfhost_parse_canonicalize_module(&mut parse_ctx, &parse_env, &src)?;

            let mut eval_ctx = mk_ctx(cli);
            let prelude = build_prelude(&mut eval_ctx);
            (eval_ctx, prelude.env, forms)
        }
    };

    let (stage1, stage2) = if stage1_pipeline || stage1_gate || stage2_gate {
        let out = gc_opt::stage1_pipeline_with_limits(
            &forms,
            resolved_step_limit(cli),
            resolved_mem_limits(cli),
        )
        .map_err(|e| cli_err(EX_INTERNAL, "stage1/error", format!("{e}")))?;
        if !out.gate_report.accepts_transform(stage1_gate) {
            return Err(CliError {
                exit_code: EX_OBLIGATIONS,
                json: JsonError {
                    code: "obligation/stage1-validation",
                    message: "core/obligation::stage1-validation failed".to_string(),
                    context: Some(gc_opt::stage1_pipeline_json(&out)),
                },
            });
        }
        let stage2 = if stage2_gate {
            let report = gc_opt::stage2_validation_report(&out.transformed_forms);
            if !report.ok {
                return Err(CliError {
                    exit_code: EX_OBLIGATIONS,
                    json: JsonError {
                        code: "obligation/translation-validation",
                        message:
                            "core/obligation::translation-validation (stage2 CoreForm->WASM) failed"
                                .to_string(),
                        context: Some(gc_opt::stage2_report_json(&report)),
                    },
                });
            }
            Some(report)
        } else {
            None
        };
        ((stage1_pipeline || stage1_gate).then_some(out), stage2)
    } else {
        (None, None)
    };
    let forms = stage1
        .as_ref()
        .map_or(forms.as_slice(), |out| &out.transformed_forms);

    let (v, eval_backend) = eval_module_default(&mut ctx, &mut env, forms).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "eval/error",
            format!("{e}"),
            structured_failures::evaluator_context("eval/module", &e),
        )
    })?;

    ensure_no_protocol_error(&ctx, &v, false, "evaluator", "eval/result", "eval/error")?;

    let (value, value_format) = render_value_for_cli(&ctx, &v);
    let env = JsonEnvelope {
        ok: true,
        kind: "genesis/eval-v0.2",
        data: Some(serde_json::json!({
            "file": file.display().to_string(),
            "engine": engine.as_str(),
            "selfhost_artifact": selfhost_artifact_identity_for_engine(cli, engine),
            "kernel_eval_backend": eval_backend.as_str(),
            "stage1": stage1.as_ref().map(gc_opt::stage1_pipeline_json),
            "stage2": stage2.as_ref().map(gc_opt::stage2_report_json),
            "value": value,
            "value_format": value_format,
        })),
        error: None,
    };
    Ok(CmdOut {
        exit_code: EX_OK,
        stdout: if cli.json {
            String::new()
        } else {
            format!("{value}\n")
        },
        json: json_envelope_value(env)?,
    })
}

pub(super) fn cmd_explain(
    cli: &Cli,
    file: &PathBuf,
    engine: Option<FmtEngine>,
    contract_src: &str,
    msg_src: &str,
) -> Result<CmdOut, CliError> {
    let engine = resolved_engine(cli, "explain", engine)?;
    let src = std::fs::read_to_string(file)
        .with_context(|| format!("read {}", file.display()))
        .map_err(|e| cli_err(EX_IO, "io/read", format!("{e}")))?;
    let (mut ctx, mut env, forms, contract_term, msg_term) = match engine {
        #[cfg(feature = "parity-harness")]
        FmtEngine::Rust => {
            let forms = parse_module(&src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/coreform",
                    e.to_string(),
                    structured_failures::parser_context("explain/parse", file, &src, &e),
                )
            })?;
            let forms = canonicalize_module(forms)
                .map_err(|e| cli_err(EX_PARSE, "canon/coreform", e.to_string()))?;
            let contract_term = parse_term(contract_src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/term",
                    format!("--contract: {e}"),
                    structured_failures::parser_context(
                        "explain/parse-contract",
                        Path::new("<contract>"),
                        contract_src,
                        &e,
                    ),
                )
            })?;
            let msg_term = parse_term(msg_src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/term",
                    format!("--msg: {e}"),
                    structured_failures::parser_context(
                        "explain/parse-message",
                        Path::new("<message>"),
                        msg_src,
                        &e,
                    ),
                )
            })?;
            let mut ctx = mk_ctx(cli);
            let prelude = build_prelude(&mut ctx);
            (ctx, prelude.env, forms, contract_term, msg_term)
        }
        FmtEngine::Selfhost => {
            // Parse/canonicalize with selfhost bindings loaded, then evaluate in a fresh
            // prelude-only env so contract closure hashing matches the rust frontend path.
            let mut parse_ctx = EvalCtx::with_step_limit(None);
            parse_ctx.set_mem_limits(resolved_mem_limits(cli));
            let prelude = build_prelude(&mut parse_ctx);
            let mut parse_env = prelude.env;
            load_runtime_selfhost_toolchain(cli, &mut parse_ctx, &mut parse_env)?;

            parse_ctx.steps = 0;
            parse_ctx.step_limit = None;
            let forms = selfhost_parse_canonicalize_module(&mut parse_ctx, &parse_env, &src)?;
            let contract_term =
                selfhost_parse_term(&mut parse_ctx, &parse_env, contract_src, "--contract")?;
            let msg_term = selfhost_parse_term(&mut parse_ctx, &parse_env, msg_src, "--msg")?;

            let mut eval_ctx = mk_ctx(cli);
            let prelude = build_prelude(&mut eval_ctx);
            (eval_ctx, prelude.env, forms, contract_term, msg_term)
        }
    };

    let (_, eval_backend) = eval_module_default(&mut ctx, &mut env, &forms).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "eval/error",
            format!("{e}"),
            structured_failures::evaluator_context("explain/module", &e),
        )
    })?;

    let contract = eval_term(&mut ctx, &env, &contract_term).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "eval/error",
            format!("--contract: {e}"),
            structured_failures::evaluator_context("explain/contract", &e),
        )
    })?;

    let msg_val = Value::data(msg_term);

    let explain = env.get("core/contract::explain").ok_or_else(|| {
        cli_err(
            EX_INTERNAL,
            "prelude/missing",
            "missing prelude binding core/contract::explain",
        )
    })?;
    let r = explain
        .apply(&mut ctx, contract)
        .map_err(|e| {
            cli_err_with_context(
                EX_EVAL,
                "eval/error",
                format!("apply contract: {e}"),
                structured_failures::evaluator_context("explain/apply-contract", &e),
            )
        })?
        .apply(&mut ctx, msg_val)
        .map_err(|e| {
            cli_err_with_context(
                EX_EVAL,
                "eval/error",
                format!("explain failed: {e}"),
                structured_failures::evaluator_context("explain/dispatch", &e),
            )
        })?;

    let (value, value_format) = render_value_for_cli(&ctx, &r);
    let env = JsonEnvelope {
        ok: true,
        kind: "genesis/explain-v0.2",
        data: Some(serde_json::json!({
            "file": file.display().to_string(),
            "engine": engine.as_str(),
            "selfhost_artifact": selfhost_artifact_identity_for_engine(cli, engine),
            "kernel_eval_backend": eval_backend.as_str(),
            "contract": contract_src,
            "msg": msg_src,
            "trace": value,
            "trace_format": value_format,
        })),
        error: None,
    };
    Ok(CmdOut {
        exit_code: EX_OK,
        stdout: if cli.json {
            String::new()
        } else {
            format!("{value}\n")
        },
        json: json_envelope_value(env)?,
    })
}

pub(super) fn cmd_run(
    cli: &Cli,
    flavor: Flavor,
    file: &Path,
    engine: Option<FmtEngine>,
    caps: &Path,
    log: Option<&Path>,
) -> Result<CmdOut, CliError> {
    let engine = resolved_engine(cli, "run", engine)?;
    let src = std::fs::read_to_string(file)
        .with_context(|| format!("read {}", file.display()))
        .map_err(|e| cli_err(EX_IO, "io/read", format!("{e}")))?;
    let (forms, program_hash) = match engine {
        #[cfg(feature = "parity-harness")]
        FmtEngine::Rust => {
            let forms = parse_module(&src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/coreform",
                    e.to_string(),
                    structured_failures::parser_context("run/parse", file, &src, &e),
                )
            })?;
            let forms = canonicalize_module(forms)
                .map_err(|e| cli_err(EX_PARSE, "canon/coreform", e.to_string()))?;
            let program_hash = hash_module(&forms);
            (forms, program_hash)
        }
        FmtEngine::Selfhost => {
            // Parse/canonicalize with selfhost bindings loaded, then evaluate in a fresh
            // prelude-only env so closure/request hashing matches the rust frontend path.
            let mut parse_ctx = EvalCtx::with_step_limit(None);
            parse_ctx.set_mem_limits(resolved_mem_limits(cli));
            let prelude = build_prelude(&mut parse_ctx);
            let mut parse_env = prelude.env;
            load_runtime_selfhost_toolchain(cli, &mut parse_ctx, &mut parse_env)?;

            parse_ctx.steps = 0;
            parse_ctx.step_limit = None;
            let frontend = selfhost_frontend_module_at(&mut parse_ctx, &parse_env, &src, file)?;

            (frontend.forms, frontend.module_hash)
        }
    };

    let mut ctx = mk_ctx(cli);
    let mut env = build_prelude(&mut ctx).env;

    let policy = load_caps_policy(cli, caps)?;

    let (prog, eval_backend) = eval_module_default(&mut ctx, &mut env, &forms).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "eval/error",
            format!("{e}"),
            structured_failures::evaluator_context("run/evaluate", &e),
        )
    })?;

    let toolchain = match flavor {
        Flavor::Native => format!("genesis/{} (native)", env!("CARGO_PKG_VERSION")),
        Flavor::Wasi => format!("genesis_wasi/{} (wasi)", env!("CARGO_PKG_VERSION")),
    };
    let r = gc_effects::run(&mut ctx, &policy, prog, program_hash, toolchain).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "effects/run",
            format!("{e}"),
            structured_failures::effects_context("run/effects", &e),
        )
    })?;
    enforce_no_legacy_semantic_fallback_in_selfhost_only(cli, "run", &r.log)?;

    let log_path = log
        .map(PathBuf::from)
        .unwrap_or_else(|| file.with_extension("gclog"));
    std::fs::write(&log_path, r.log.to_string_canonical() + "\n")
        .with_context(|| format!("write {}", log_path.display()))
        .map_err(|e| cli_err(EX_IO, "io/write", format!("{e}")))?;

    let denied_op = r
        .log
        .entries
        .iter()
        .find(|entry| entry.decision == Decision::Deny)
        .map(|entry| entry.op.clone());
    let denied = denied_op.is_some();
    ensure_no_runner_protocol_error(&ctx, &r.value, denied)?;
    let exit_code = if denied { EX_CAPS_DENIED } else { EX_OK };
    let error = denied_op.as_ref().map(|op| JsonError {
        code: "caps/denied",
        message: format!("capability denied for effect operation {op}"),
        context: Some(
            structured_failures::FailureContext::new("policy", "capability-denied", "run/effects")
                .fact("effect_op", op.clone())
                .fact("blocking_capability", op.clone())
                .into_value(),
        ),
    });

    let (value, value_format) = render_value_for_cli(&ctx, &r.value);
    let env = JsonEnvelope {
        ok: !denied,
        kind: "genesis/run-v0.2",
        data: Some(serde_json::json!({
            "file": file.display().to_string(),
            "engine": engine.as_str(),
            "selfhost_artifact": selfhost_artifact_identity_for_engine(cli, engine),
            "kernel_eval_backend": eval_backend.as_str(),
            "caps": caps.display().to_string(),
            "log": log_path.display().to_string(),
            "program_hash_hex": hex32(program_hash),
            "denied": denied,
            "entries": r.log.entries.len(),
            "value": value,
            "value_format": value_format,
        })),
        error,
    };
    Ok(CmdOut {
        exit_code,
        stdout: if cli.json {
            String::new()
        } else {
            format!("{value}\n")
        },
        json: json_envelope_value(env)?,
    })
}

pub(super) fn default_log_path(op: &str) -> PathBuf {
    let dir = PathBuf::from(".genesis").join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let stamp = format!(
        "{}-{}",
        crate::platform_process_id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    dir.join(format!("{op}-{stamp}.gclog"))
}

pub(super) fn cmd_replay(
    cli: &Cli,
    file: &PathBuf,
    engine: Option<FmtEngine>,
    log_path: &PathBuf,
    store_dir: Option<&Path>,
    migrate_to: Option<&Path>,
) -> Result<CmdOut, CliError> {
    let engine = resolved_engine(cli, "replay", engine)?;
    if migrate_to.is_some() && engine != FmtEngine::Selfhost {
        return Err(cli_err(
            EX_REPLAY_MISMATCH,
            "replay/mismatch",
            "log migration requires the self-hosted replay authority",
        ));
    }
    let src = std::fs::read_to_string(file)
        .with_context(|| format!("read {}", file.display()))
        .map_err(|e| cli_err(EX_IO, "io/read", format!("{e}")))?;
    let (forms, program_hash) = match engine {
        #[cfg(feature = "parity-harness")]
        FmtEngine::Rust => {
            let forms = parse_module(&src).map_err(|e| {
                cli_err_with_context(
                    EX_PARSE,
                    "parse/coreform",
                    e.to_string(),
                    structured_failures::parser_context("replay/parse-program", file, &src, &e),
                )
            })?;
            let forms = canonicalize_module(forms)
                .map_err(|e| cli_err(EX_PARSE, "canon/coreform", e.to_string()))?;
            let program_hash = hash_module(&forms);
            (forms, program_hash)
        }
        FmtEngine::Selfhost => {
            // Parse/canonicalize with selfhost bindings loaded, then evaluate in a fresh
            // prelude-only env so closure/request hashing matches the rust frontend path.
            let mut parse_ctx = EvalCtx::with_step_limit(None);
            parse_ctx.set_mem_limits(resolved_mem_limits(cli));
            let prelude = build_prelude(&mut parse_ctx);
            let mut parse_env = prelude.env;
            load_runtime_selfhost_toolchain(cli, &mut parse_ctx, &mut parse_env)?;

            parse_ctx.steps = 0;
            parse_ctx.step_limit = None;
            let frontend = selfhost_frontend_module_at(&mut parse_ctx, &parse_env, &src, file)?;

            (frontend.forms, frontend.module_hash)
        }
    };

    let log_src = std::fs::read_to_string(log_path)
        .with_context(|| format!("read {}", log_path.display()))
        .map_err(|e| cli_err(EX_IO, "io/read", format!("{e}")))?;
    let log_term = parse_term(&log_src).map_err(|e| {
        cli_err_with_context(
            EX_PARSE,
            "parse/log",
            e.to_string(),
            structured_failures::parser_context("replay/parse-log", log_path, &log_src, &e),
        )
    })?;
    let log = EffectLog::from_term(&log_term).map_err(|e| {
        cli_err_with_context(
            EX_PARSE,
            "parse/log",
            format!("{e}"),
            structured_failures::effects_context("replay/decode-log", &e),
        )
    })?;
    let hash_profile =
        gc_effects::runtime_hash_profile_for_log_version(log.version).map_err(|error| {
            cli_err_with_context(
                EX_REPLAY_MISMATCH,
                "replay/mismatch",
                error.to_string(),
                structured_failures::effects_context("replay/log-profile", &error),
            )
        })?;
    let mut ctx = mk_ctx(cli);
    ctx.set_runtime_hash_profile(hash_profile);
    let mut env = build_prelude(&mut ctx).env;
    let (prog, eval_backend) = eval_module_default(&mut ctx, &mut env, &forms).map_err(|e| {
        cli_err_with_context(
            EX_EVAL,
            "eval/error",
            format!("{e}"),
            structured_failures::evaluator_context("replay/evaluate", &e),
        )
    })?;
    let store = match store_dir {
        Some(p) => Some(
            gc_effects::ArtifactStore::open(p)
                .map_err(|e| cli_err(EX_IO, "io/store", format!("{e}")))?,
        ),
        None => None,
    };
    let mut migrated_log = None;
    let replayed = match engine {
        #[cfg(feature = "parity-harness")]
        FmtEngine::Rust => {
            if log.program_hash != program_hash {
                return Err(cli_err_with_context(
                    EX_REPLAY_MISMATCH,
                    "replay/program-hash-mismatch",
                    "program hash mismatch: log is for different program",
                    structured_failures::FailureContext::new(
                        "replay",
                        "program-hash-mismatch",
                        "replay/verify-program",
                    )
                    .fact("expected_program_hash", hex32(program_hash))
                    .fact("logged_program_hash", hex32(log.program_hash))
                    .into_value(),
                ));
            }
            gc_effects::replay_with_store(&mut ctx, prog, &log, store.as_ref())
        }
        FmtEngine::Selfhost => {
            let artifact = require_explicit_selfhost_artifact(cli, "replay authority")?;
            let mode = resolved_selfhost_bootstrap_mode(cli);
            if migrate_to.is_some() {
                let mut current_ctx = mk_ctx(cli);
                let mut current_env = build_prelude(&mut current_ctx).env;
                let (current_program, _) = eval_module_default(
                    &mut current_ctx,
                    &mut current_env,
                    &forms,
                )
                .map_err(|e| {
                    cli_err_with_context(
                        EX_EVAL,
                        "eval/error",
                        e.to_string(),
                        structured_failures::evaluator_context("replay/migrate-evaluate", &e),
                    )
                })?;
                gc_effects::migrate_v3_effect_log(
                    (&mut ctx, prog),
                    (&mut current_ctx, current_program),
                    &log,
                    store.as_ref(),
                    program_hash,
                    mode,
                    Some(artifact.as_path()),
                )
                .map(|result| {
                    migrated_log = Some(result.log);
                    result.value
                })
            } else {
                gc_effects::replay_with_selfhost_authority(
                    &mut ctx,
                    prog,
                    &log,
                    store.as_ref(),
                    program_hash,
                    mode,
                    Some(artifact.as_path()),
                )
            }
        }
    };
    let v = replayed.map_err(|error| {
        if let gc_effects::EffectsError::ReplayRejected { code, message } = &error
            && code == "replay/program-hash-mismatch"
        {
            return cli_err_with_context(
                EX_REPLAY_MISMATCH,
                "replay/program-hash-mismatch",
                message,
                structured_failures::FailureContext::new(
                    "replay",
                    "program-hash-mismatch",
                    "replay/verify-program",
                )
                .fact("expected_program_hash", hex32(program_hash))
                .fact("logged_program_hash", hex32(log.program_hash))
                .into_value(),
            );
        }
        let code = match error {
            gc_effects::EffectsError::ReplayMismatch(_)
            | gc_effects::EffectsError::ReplayRejected { .. } => "replay/mismatch",
            _ => "replay/error",
        };
        let context = structured_failures::effects_context("replay/execute", &error);
        cli_err_with_context(EX_REPLAY_MISMATCH, code, format!("{error}"), context)
    })?;
    if let (Some(path), Some(migrated)) = (migrate_to, migrated_log) {
        let encoded = migrated.to_string_canonical() + "\n";
        crate::atomic_file::write_atomic_new(path, encoded.as_bytes())
            .map_err(|e| cli_err(EX_IO, "io/write", format!("write {}: {e}", path.display())))?;
    }
    let (value, value_format) = render_value_for_cli(&ctx, &v);
    let env = JsonEnvelope {
        ok: true,
        kind: "genesis/replay-v0.2",
        data: Some(serde_json::json!({
            "file": file.display().to_string(),
            "engine": engine.as_str(),
            "selfhost_artifact": selfhost_artifact_identity_for_engine(cli, engine),
            "kernel_eval_backend": eval_backend.as_str(),
            "log": log_path.display().to_string(),
            "store": store_dir.map(|p| p.display().to_string()),
            "value": value,
            "value_format": value_format,
        })),
        error: None,
    };
    Ok(CmdOut {
        exit_code: EX_OK,
        stdout: if cli.json {
            String::new()
        } else {
            format!("{value}\n")
        },
        json: json_envelope_value(env)?,
    })
}
