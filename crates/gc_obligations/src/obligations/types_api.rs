#[derive(Debug, Clone)]
pub struct ObligationResult {
    pub name: String,
    pub ok: bool,
    pub artifact: Option<String>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PackageTestResult {
    pub ok: bool,
    pub acceptance_artifact: String,
    pub obligation_results: Vec<ObligationResult>,
}

#[derive(Debug, Clone)]
pub struct PackageTypecheckResult {
    pub ok: bool,
    pub report_coreform: String,
    pub diagnostics: Vec<TypecheckDiagnostic>,
}

#[derive(Debug, Clone)]
struct LoadedModule {
    entry: ModuleEntry,
    abs_path: PathBuf,
    forms: Vec<Term>,
    meta: Option<Term>,
    hash: [u8; 32],
}

#[derive(Debug, Clone)]
struct ModuleEval {
    path: PathBuf,
    env: Env,
    defined: BTreeMap<String, Value>,
    exports: Vec<String>,
    export_scope: Option<Env>,
}

#[derive(Debug, Clone)]
struct TestId {
    suite_sym: String,
    test_name: String,
}

#[derive(Debug, Clone)]
struct TestRun {
    id: TestId,
    sealed_error: bool,
    expected_hash: Option<[u8; 32]>,
    effect_log: Option<EffectLog>,
    steps: u64,
    effect_entries: u64,
    effect_log_bytes: u64,
    value_hash: [u8; 32],
}

#[derive(Clone, Copy, Debug)]
struct KernelLimits {
    step_limit: StepLimit,
    mem_limits: MemLimits,
}

const OBLIGATION_TEST_WORKERS_ENV: &str = "GENESIS_TEST_WORKERS";
const OBLIGATION_CACHE_DISABLE_ENV: &str = "GENESIS_OBLIGATION_CACHE_DISABLE";

pub fn parse_canonicalize_module_source_with_frontend(
    src: &str,
    frontend: &CoreformFrontend,
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<Vec<Term>, ObligationError> {
    enforce_frontend_allowed(frontend, "parse/canonicalize")?;
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    if frontend_is_rust(frontend) {
        let forms = parse_module(src).map_err(|pe| ObligationError::Module(format!("{pe}")))?;
        canonicalize_module(forms).map_err(|e| ObligationError::Module(e.to_string()))
    } else {
        let CoreformFrontend::Selfhost(cfg) = frontend else {
            return Err(ObligationError::Module(
                "invalid frontend dispatch in parse/canonicalize".to_string(),
            ));
        };
        // Toolchain bootstrap is trusted and therefore uncharged.
        let mut ctx = EvalCtx::with_step_limit(None);
        ctx.set_mem_limits(limits.mem_limits);
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;
        load_selfhost_coreform_toolchain_v1_with_mode(
            &mut ctx,
            &mut env,
            cfg.bootstrap_mode,
            cfg.artifact.as_deref(),
        )
        .map_err(|e| ObligationError::Module(format!("selfhost/init: {e}")))?;

        // Apply user/configured limits to parse+canonicalize work.
        ctx.steps = 0;
        ctx.step_limit = limits.step_limit.resolve();
        selfhost_parse_canonicalize_module(&mut ctx, &env, src)
    }
}

pub fn hash_module_forms_with_frontend(
    forms: &[Term],
    frontend: &CoreformFrontend,
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<[u8; 32], ObligationError> {
    enforce_frontend_allowed(frontend, "module hash")?;
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    if frontend_is_rust(frontend) {
        Ok(hash_module(forms))
    } else {
        let CoreformFrontend::Selfhost(cfg) = frontend else {
            return Err(ObligationError::Module(
                "invalid frontend dispatch in module hash".to_string(),
            ));
        };
        // Toolchain bootstrap is trusted and therefore uncharged.
        let mut ctx = EvalCtx::with_step_limit(None);
        ctx.set_mem_limits(limits.mem_limits);
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;
        load_selfhost_coreform_toolchain_v1_with_mode(
            &mut ctx,
            &mut env,
            cfg.bootstrap_mode,
            cfg.artifact.as_deref(),
        )
        .map_err(|e| ObligationError::Module(format!("selfhost/init: {e}")))?;

        // Apply user/configured limits to hash work.
        ctx.steps = 0;
        ctx.step_limit = limits.step_limit.resolve();
        selfhost_hash_module_forms(&mut ctx, &env, forms)
    }
}

fn mk_eval_ctx(limits: KernelLimits) -> EvalCtx {
    let mut ctx = EvalCtx::with_step_limit(limits.step_limit.resolve());
    ctx.set_mem_limits(limits.mem_limits);
    ctx
}

pub fn pack(pkg_toml: &Path) -> Result<String, ObligationError> {
    pack_with_limits_and_frontend(
        pkg_toml,
        StepLimit::Default,
        MemLimits::default(),
        default_coreform_frontend(),
    )
}

pub fn pack_with_frontend(
    pkg_toml: &Path,
    frontend: CoreformFrontend,
) -> Result<String, ObligationError> {
    pack_with_limits_and_frontend(pkg_toml, StepLimit::Default, MemLimits::default(), frontend)
}

pub fn pack_with_limits_and_frontend(
    pkg_toml: &Path,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
) -> Result<String, ObligationError> {
    pack_with_limits_and_store(pkg_toml, step_limit, mem_limits, frontend, None)
}

/// Pin the closure in its workspace. An explicit store receives every nested package record.
pub fn pack_with_limits_and_store(
    pkg_toml: &Path,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
    destination: Option<&EvidenceStore>,
) -> Result<String, ObligationError> {
    let (manifest, pkg_dir) = load_package_manifest_with_frontend(pkg_toml, &frontend)?;
    let step_limit = effective_step_limit(&manifest, step_limit)?;
    let mem_limits = effective_mem_limits(&manifest, mem_limits);
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    let modules = load_modules(&pkg_dir, &manifest.modules, &frontend, limits)?;

    // Compute dependency package hashes (recursive) to lock.
    let deps = pack_dep_hashes(
        &pkg_dir,
        &manifest.dependencies,
        &frontend,
        limits,
        destination,
    )?;

    // Update package.toml in-place with pinned module + dependency hashes.
    pin_manifest_hashes(pkg_toml, &manifest, &modules, &deps)?;

    // Create a canonical package record artifact and return its content hash.
    let record = package_record_term(&manifest, &modules, &deps);
    match destination {
        Some(store) => store.put_term(&record),
        None => EvidenceStore::open(&pkg_dir)?.put_term(&record),
    }
}

/// Compute the package artifact hash without modifying `package.toml`.
///
/// This requires pinned module hashes and pinned dependency hashes to match.
pub fn package_artifact_hash(pkg_toml: &Path) -> Result<String, ObligationError> {
    package_artifact_hash_with_limits_and_frontend(
        pkg_toml,
        StepLimit::Default,
        MemLimits::default(),
        default_coreform_frontend(),
    )
}

pub fn package_artifact_hash_with_limits_and_frontend(
    pkg_toml: &Path,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
) -> Result<String, ObligationError> {
    let mut visited = std::collections::BTreeSet::new();
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    compute_package_artifact_hash(pkg_toml, true, &mut visited, &frontend, limits)
}

pub fn test_package(
    pkg_toml: &Path,
    caps_override: Option<&Path>,
) -> Result<PackageTestResult, ObligationError> {
    test_package_with_step_limit(
        pkg_toml,
        caps_override,
        StepLimit::Default,
        MemLimits::default(),
    )
}

pub fn test_package_with_step_limit(
    pkg_toml: &Path,
    caps_override: Option<&Path>,
    step_limit: StepLimit,
    mem_limits: MemLimits,
) -> Result<PackageTestResult, ObligationError> {
    test_package_with_step_limit_and_frontend(
        pkg_toml,
        caps_override,
        step_limit,
        mem_limits,
        default_coreform_frontend(),
    )
}

pub fn test_package_with_step_limit_and_frontend(
    pkg_toml: &Path,
    caps_override: Option<&Path>,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
) -> Result<PackageTestResult, ObligationError> {
    test_package_with_execution(
        pkg_toml,
        caps_override,
        step_limit,
        mem_limits,
        frontend,
        PackageTestExecution::Live,
    )
}

/// Preview evaluates a private candidate and refuses tests requiring a live host operation.
#[derive(Clone, Copy)]
pub enum PackageTestExecution<'a> {
    Live,
    Proposal {
        store: &'a EvidenceStore,
        original_manifest: &'a Path,
        changed_modules: &'a BTreeMap<String, ([u8; 32], [u8; 32])>,
    },
}

pub fn test_package_with_execution(
    pkg_toml: &Path,
    caps_override: Option<&Path>,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
    execution: PackageTestExecution<'_>,
) -> Result<PackageTestResult, ObligationError> {
    let (manifest, pkg_dir) = load_package_manifest_with_frontend(pkg_toml, &frontend)?;
    let step_limit = effective_step_limit(&manifest, step_limit)?;
    let mem_limits = effective_mem_limits(&manifest, mem_limits);
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    let store = match execution {
        PackageTestExecution::Live => EvidenceStore::open(&pkg_dir)?,
        PackageTestExecution::Proposal { store, .. } => store.clone(),
    };

    let policy_path = caps_override
        .map(PathBuf::from)
        .or_else(|| manifest.caps_policy.as_ref().map(|p| pkg_dir.join(p)));
    let (modules, caps, caps_policy_hash) = match evaluate_preflight_with_authority(
        &store,
        &pkg_dir,
        &manifest,
        policy_path.as_deref(),
        &frontend,
        limits,
    )? {
        PreflightAuthorityOutcome::Passed {
            modules,
            caps,
            caps_policy_hash,
        } => (modules, *caps, caps_policy_hash),
        PreflightAuthorityOutcome::Failed(ob) => {
            let acceptance = acceptance_term(&manifest, false, std::slice::from_ref(&ob));
            let acceptance_artifact = store.put_term(&acceptance)?;
            write_last_acceptance(&pkg_dir, &acceptance_artifact)?;
            return Ok(PackageTestResult {
                ok: false,
                acceptance_artifact,
                obligation_results: vec![ob],
            });
        }
    };

    let (test_host, cache_key) = match execution {
        PackageTestExecution::Live => {
            let key = obligation_cache_key(
                pkg_toml,
                &manifest,
                &modules,
                caps_policy_hash.as_deref(),
                limits,
                &frontend,
            )?;
            if let Some(cached) = try_load_cached_test_result(&pkg_dir, &store, &key)? {
                return Ok(cached);
            }
            (Some(&caps), Some(key))
        }
        PackageTestExecution::Proposal { .. } => (None, None),
    };
    let test_runs =
        run_tests_with_frontend(&pkg_dir, &manifest, &modules, test_host, limits, &frontend)?;

    let obligation_plan = obligation_plan_symbols(&manifest.obligations)?;
    let replay_observations = if obligation_plan.iter().any(|obligation| {
        matches!(
            obligation.as_str(),
            "core/obligation::replayable-tests" | "core/obligation::concurrency-replay"
        )
    }) {
        Some(replay_observations(
            &store, &pkg_dir, &manifest, &modules, &test_runs, &frontend, limits,
        )?)
    } else {
        None
    };
    let mut obligation_results = Vec::new();
    for ob in &obligation_plan {
        let r = match ob.as_str() {
            "core/obligation::unit-tests" => {
                obligation_unit_tests(&store, &manifest, &test_runs, &frontend, limits)
            }
            "core/obligation::budgets" => {
                obligation_budgets(&store, &manifest, &test_runs, &frontend, limits)
            }
            "core/obligation::property-tests" => {
                obligation_property_tests(&store, &pkg_dir, &manifest, &modules, &frontend, limits)
            }
            "core/obligation::coverage" => obligation_coverage(CoverageRunArgs {
                store: &store,
                pkg_dir: &pkg_dir,
                manifest: &manifest,
                modules: &modules,
                tests: &test_runs,
                limits,
                frontend: &frontend,
                profile: CoverageProfile::Symbol,
                obligation_name: "core/obligation::coverage",
            }),
            "core/obligation::coverage-decision" => obligation_coverage(CoverageRunArgs {
                store: &store,
                pkg_dir: &pkg_dir,
                manifest: &manifest,
                modules: &modules,
                tests: &test_runs,
                limits,
                frontend: &frontend,
                profile: CoverageProfile::Decision,
                obligation_name: "core/obligation::coverage-decision",
            }),
            "core/obligation::coverage-mcdc" => obligation_coverage(CoverageRunArgs {
                store: &store,
                pkg_dir: &pkg_dir,
                manifest: &manifest,
                modules: &modules,
                tests: &test_runs,
                limits,
                frontend: &frontend,
                profile: CoverageProfile::Mcdc,
                obligation_name: "core/obligation::coverage-mcdc",
            }),
            "core/obligation::determinism" => {
                obligation_determinism(&store, &manifest, &modules, &test_runs, &frontend, limits)
            }
            "core/obligation::capabilities-declared" => {
                obligation_caps_declared(&store, &manifest, &modules, &test_runs, &frontend, limits)
            }
            "core/obligation::replayable-tests" => run_replay_authority(
                ObligationAuthorityOperation::ReplayableTests,
                &store,
                &manifest,
                replay_observations.as_deref().unwrap_or_default(),
                &frontend,
                limits,
            ),
            "core/obligation::concurrency-replay" => run_replay_authority(
                ObligationAuthorityOperation::ConcurrencyReplay,
                &store,
                &manifest,
                replay_observations.as_deref().unwrap_or_default(),
                &frontend,
                limits,
            ),
            "core/obligation::typecheck" => {
                obligation_typecheck(&store, &manifest, &modules, &frontend, limits, false)
            }
            "core/obligation::typecheck-strict" => {
                obligation_typecheck(&store, &manifest, &modules, &frontend, limits, true)
            }
            "core/obligation::stage1-validation" => {
                obligation_stage1_validation(&store, &manifest, &modules, &frontend, limits)
            }
            "core/obligation::translation-validation" => match execution {
                PackageTestExecution::Proposal {
                    original_manifest,
                    changed_modules,
                    ..
                } => crate::obligation_translation::validate_proposed_translation(
                    &store,
                    original_manifest,
                    changed_modules,
                    &manifest,
                    &modules,
                    &test_runs,
                    limits,
                    &frontend,
                ),
                PackageTestExecution::Live => obligation_translation_validation(
                    &store, &pkg_dir, &manifest, &modules, test_host, &test_runs, limits, &frontend,
                ),
            },
            "core/obligation::gfx-golden-images" => obligation_gfx::obligation_gfx_golden_images(
                &store, &pkg_dir, &manifest, &modules, &frontend, limits,
            ),
            "core/obligation::gfx-frame-budgets" => obligation_gfx::obligation_gfx_frame_budgets(
                &store, &pkg_dir, &manifest, &modules, &frontend, limits,
            ),
            "core/obligation::gfx-api-stability" => {
                obligation_gfx_api_stability(&store, &manifest, &modules, &frontend, limits)
            }
            "core/obligation::lint" => {
                obligation_lint(&store, &manifest, &modules, &frontend, limits)
            }
            "core/obligation::ai-style" => {
                obligation_ai_style(&store, &manifest, &modules, &frontend, limits)
            }
            other => {
                return Err(ObligationError::Test(format!(
                    "core/obligation::plan emitted unsupported obligation {other}"
                )));
            }
        }?;
        obligation_results.push(r);
    }
    let ok_all = obligation_acceptance_ok(&obligation_results)?;

    let acceptance = acceptance_term(&manifest, ok_all, &obligation_results);
    let acceptance_artifact = store.put_term(&acceptance)?;
    write_last_acceptance(&pkg_dir, &acceptance_artifact)?;
    let result = PackageTestResult {
        ok: ok_all,
        acceptance_artifact,
        obligation_results,
    };
    if let Some(key) = cache_key {
        write_cached_test_result(&pkg_dir, &key, &result)?;
    }
    Ok(result)
}

pub fn typecheck_package_with_step_limit_and_frontend(
    pkg_toml: &Path,
    step_limit: StepLimit,
    mem_limits: MemLimits,
    frontend: CoreformFrontend,
    strict_sound: bool,
) -> Result<PackageTypecheckResult, ObligationError> {
    let (manifest, pkg_dir) = load_package_manifest_with_frontend(pkg_toml, &frontend)?;
    let limits = KernelLimits {
        step_limit,
        mem_limits,
    };
    let modules = load_modules(&pkg_dir, &manifest.modules, &frontend, limits)?;
    let report = typecheck_report_with_frontend(&modules, &frontend, limits, strict_sound)?;
    let report_coreform = print_term(&report.to_term());
    Ok(PackageTypecheckResult {
        ok: report.ok,
        report_coreform,
        diagnostics: report.diagnostics,
    })
}
