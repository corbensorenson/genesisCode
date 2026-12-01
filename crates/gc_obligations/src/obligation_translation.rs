use super::*;
use crate::obligation_authority::{
    TranslationModuleObservation, TranslationObservation, TranslationOriginalTestObservation,
    TranslationStage2Observation, TranslationStage2Status, TranslationTestObservation,
    evaluate_translation_obligation_with_authority,
};

fn stage2_value_kind(kind: gc_opt::Stage2ValueKind) -> String {
    match kind {
        gc_opt::Stage2ValueKind::Int => ":int",
        gc_opt::Stage2ValueKind::Bool => ":bool",
        gc_opt::Stage2ValueKind::Nil => ":nil",
        gc_opt::Stage2ValueKind::Sym => ":sym",
        gc_opt::Stage2ValueKind::Str => ":str",
        gc_opt::Stage2ValueKind::Bytes => ":bytes",
        gc_opt::Stage2ValueKind::Term => ":term",
    }
    .to_string()
}

fn stage2_observation(report: gc_opt::Stage2ValidationReport) -> TranslationStage2Observation {
    let complete = report.wasm_value_hash.is_some();
    // A complete stage-2 report can fail only its two value-equivalence checks.
    // Convert that mechanism result to the primitive equality fact; do not
    // transport the legacy gate verdict or its derived mismatch messages.
    let result_equal = complete.then_some(report.ok);
    let status = if complete {
        TranslationStage2Status::Complete
    } else if report.supported {
        TranslationStage2Status::Failed
    } else {
        TranslationStage2Status::Unsupported
    };
    let mechanism_errors = if complete { Vec::new() } else { report.errors };
    TranslationStage2Observation {
        status,
        module_hash: report.module_hash,
        wasm_hash: report.wasm_hash,
        value_kind: report.value_kind.map(stage2_value_kind),
        original_value_hash: report.original_value_hash,
        result_equal,
        wasm_value_hash: report.wasm_value_hash,
        wasm_bytes_len: report.wasm_bytes_len.map(|value| value as u64),
        mechanism_errors,
    }
}

fn original_test_observation(test: &TestRun) -> TranslationOriginalTestObservation {
    TranslationOriginalTestObservation {
        suite: test.id.suite_sym.clone(),
        name: test.id.test_name.clone(),
        sealed_error: test.sealed_error,
        expected_hash: test.expected_hash,
        actual_hash: test.value_hash,
    }
}

fn initialize_selfhost_optimizer(
    frontend: &CoreformFrontend,
    limits: KernelLimits,
) -> Result<(Option<EvalCtx>, Option<Env>), ObligationError> {
    let CoreformFrontend::Selfhost(config) = frontend else {
        return Ok((None, None));
    };
    let mut context = EvalCtx::with_step_limit(None);
    context.set_mem_limits(limits.mem_limits);
    let prelude = build_prelude(&mut context);
    let mut environment = prelude.env;
    load_selfhost_coreform_toolchain_v1_with_mode(
        &mut context,
        &mut environment,
        config.bootstrap_mode,
        config.artifact.as_deref(),
    )
    .map_err(|error| ObligationError::Opt(format!("selfhost/init: {error}")))?;
    context.steps = 0;
    context.step_limit = limits.step_limit.resolve();
    Ok((Some(context), Some(environment)))
}

fn optimized_module_forms(
    module: &LoadedModule,
    rust_forms: &[Term],
    frontend: &CoreformFrontend,
    selfhost_context: &mut Option<EvalCtx>,
    selfhost_environment: &Option<Env>,
) -> Result<Vec<Term>, ObligationError> {
    if coreform_frontend_is_rust(frontend) {
        return Ok(rust_forms.to_vec());
    }
    let context = selfhost_context.as_mut().ok_or_else(|| {
        ObligationError::Opt("selfhost optimizer context was not initialized".to_string())
    })?;
    let environment = selfhost_environment.as_ref().ok_or_else(|| {
        ObligationError::Opt("selfhost optimizer environment was not initialized".to_string())
    })?;
    let raw = selfhost_optimize_module_forms(context, environment, &module.forms)?;
    let selfhost_forms = canonicalize_module(raw).map_err(|error| {
        ObligationError::Opt(format!("selfhost optimize canonicalize: {error}"))
    })?;
    if selfhost_forms != rust_forms {
        return Err(ObligationError::Opt(format!(
            "selfhost core/cli::optimize-module parity mismatch for {} (rust={} selfhost={})",
            module.entry.path,
            hex32(hash_module(rust_forms)),
            hex32(hash_module(&selfhost_forms)),
        )));
    }
    Ok(selfhost_forms)
}

#[expect(
    clippy::too_many_arguments,
    reason = "translation execution requires explicit package/test/frontend context"
)]
pub(super) fn obligation_translation_validation(
    store: &EvidenceStore,
    pkg_dir: &Path,
    manifest: &PackageManifest,
    modules: &[LoadedModule],
    caps: Option<&CapsPolicy>,
    test_runs: &[TestRun],
    limits: KernelLimits,
    frontend: &CoreformFrontend,
) -> Result<ObligationResult, ObligationError> {
    if test_runs.is_empty() {
        return evaluate_translation_obligation_with_authority(
            store,
            manifest,
            &TranslationObservation {
                modules: Vec::new(),
                original_tests: Vec::new(),
                optimized_tests: Vec::new(),
            },
            frontend,
            limits,
        );
    }

    let (mut selfhost_context, selfhost_environment) =
        initialize_selfhost_optimizer(frontend, limits)?;
    let mut optimized_modules = Vec::with_capacity(modules.len());
    let mut observations = Vec::with_capacity(modules.len());
    for module in modules {
        let original_hash = hash_module(&module.forms);
        let (raw, optimize_report) = gc_opt::optimize_module_with_report(&module.forms);
        let rust_forms = canonicalize_module(raw)
            .map_err(|error| ObligationError::Opt(format!("stage1 canonicalize: {error}")))?;
        let optimized_forms = optimized_module_forms(
            module,
            &rust_forms,
            frontend,
            &mut selfhost_context,
            &selfhost_environment,
        )?;
        let optimized_hash = hash_module(&optimized_forms);
        let stage2 = stage2_observation(gc_opt::stage2_validation_report(&optimized_forms));
        let stats = optimize_report.stats;
        observations.push(TranslationModuleObservation {
            path: module.entry.path.clone(),
            original_hash,
            optimized_hash,
            egg_runs: stats.egg_runs,
            egg_iterations: stats.iterations,
            egg_eclasses: stats.eclasses,
            egg_enodes: stats.enodes,
            rewrites: stats.rewrites_applied,
            stage2,
        });
        optimized_modules.push(LoadedModule {
            entry: module.entry.clone(),
            abs_path: module.abs_path.clone(),
            hash: optimized_hash,
            meta: extract_meta_static(&optimized_forms),
            forms: optimized_forms,
        });
    }

    let mut optimized_tests = Vec::with_capacity(test_runs.len());
    for original in test_runs {
        let optimized = run_one_test_with_frontend(
            pkg_dir,
            manifest,
            &optimized_modules,
            caps,
            original.id.clone(),
            limits,
            frontend,
        )?;
        optimized_tests.push(TranslationTestObservation {
            suite: original.id.suite_sym.clone(),
            name: original.id.test_name.clone(),
            original_hash: original.value_hash,
            optimized_hash: optimized.value_hash,
        });
    }
    evaluate_translation_obligation_with_authority(
        store,
        manifest,
        &TranslationObservation {
            modules: observations,
            original_tests: test_runs.iter().map(original_test_observation).collect(),
            optimized_tests,
        },
        frontend,
        limits,
    )
}

fn proposed_definition_changes(
    original: &[Term],
    candidate: &[Term],
    suites: &[String],
) -> Result<BTreeSet<String>, ObligationError> {
    let unsupported = || {
        ObligationError::Opt(
            "proposal must preserve top-level structure and test definitions".into(),
        )
    };
    if original.len() != candidate.len() {
        return Err(unsupported());
    }
    let mut changed = BTreeSet::new();
    for (base, next) in original.iter().zip(candidate) {
        if base == next {
            continue;
        }
        let (Some((name, _)), Some((candidate_name, _))) = (parse_def(base), parse_def(next))
        else {
            return Err(unsupported());
        };
        if name != candidate_name || name == "::meta" || suites.contains(&name) {
            return Err(unsupported());
        }
        changed.insert(name);
    }
    Ok(changed)
}

/// Evaluate the candidate already admitted by package preflight against its captured original.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit original and candidate observation inputs"
)]
pub(super) fn validate_proposed_translation(
    store: &EvidenceStore,
    original_path: &Path,
    changed_modules: &BTreeMap<String, ([u8; 32], [u8; 32])>,
    candidate_manifest: &PackageManifest,
    candidate_modules: &[LoadedModule],
    candidate_tests: &[TestRun],
    limits: KernelLimits,
    frontend: &CoreformFrontend,
) -> Result<ObligationResult, ObligationError> {
    let (original, original_dir) = load_package_manifest_with_frontend(original_path, frontend)?;
    let refuse = |message: &str| ObligationError::Opt(message.to_string());
    if original.name != candidate_manifest.name
        || original.version != candidate_manifest.version
        || original.tests != candidate_manifest.tests
    {
        return Err(refuse(
            "proposal changed the package or test suite identity",
        ));
    }
    let original_modules = load_modules(&original_dir, &original.modules, frontend, limits)?;
    if original_modules.len() != candidate_modules.len() {
        return Err(refuse("proposal changed the module inventory"));
    }

    let mut pairs = BTreeMap::new();
    let mut changed_definitions = BTreeSet::new();
    let mut observed_modules = Vec::with_capacity(candidate_modules.len());
    for (base, candidate) in original_modules.iter().zip(candidate_modules) {
        if base.entry.path != candidate.entry.path {
            return Err(refuse("proposal changed the ordered module inventory"));
        }
        let path = &base.entry.path;
        let original_hash = base.hash;
        let optimized_hash = candidate.hash;
        if original_hash != optimized_hash {
            pairs.insert(path.clone(), (original_hash, optimized_hash));
            changed_definitions.extend(proposed_definition_changes(
                &base.forms,
                &candidate.forms,
                &original.tests,
            )?);
        }
        observed_modules.push(TranslationModuleObservation {
            path: path.clone(),
            original_hash,
            optimized_hash,
            egg_runs: 0,
            egg_iterations: 0,
            egg_eclasses: 0,
            egg_enodes: 0,
            rewrites: BTreeMap::new(),
            stage2: stage2_observation(gc_opt::stage2_validation_report(&candidate.forms)),
        });
    }
    if pairs.is_empty() || &pairs != changed_modules {
        return Err(refuse(
            "observed module pairs do not match the proposed rewrite",
        ));
    }

    let original_tests = run_tests_with_frontend(
        &original_dir,
        &original,
        &original_modules,
        None,
        limits,
        frontend,
    )?;
    if original_tests.is_empty() || original_tests.len() != candidate_tests.len() {
        return Err(refuse(
            "a changed package needs matching, nonempty test observations",
        ));
    }
    let mut unobserved = changed_definitions.clone();
    let mut optimized_tests = Vec::with_capacity(candidate_tests.len());
    for (baseline, candidate) in original_tests.iter().zip(candidate_tests) {
        if baseline.id.suite_sym != candidate.id.suite_sym
            || baseline.id.test_name != candidate.id.test_name
            || baseline.expected_hash != candidate.expected_hash
        {
            return Err(refuse("proposal changed the test identity or expectation"));
        }
        if candidate.sealed_error {
            return Err(refuse("candidate test returned a sealed error"));
        }
        if !unobserved.is_empty() {
            let (observed, hits) = observe_test_with_frontend(
                &original_dir,
                &original,
                &original_modules,
                None,
                baseline.id.clone(),
                limits,
                frontend,
                Some(&unobserved),
            )?;
            if observed.sealed_error != baseline.sealed_error
                || observed.value_hash != baseline.value_hash
                || observed.expected_hash != baseline.expected_hash
            {
                return Err(refuse(
                    "instrumented baseline test differs from the comparison",
                ));
            }
            unobserved.retain(|name| !hits.contains(name));
        }
        optimized_tests.push(TranslationTestObservation {
            suite: baseline.id.suite_sym.clone(),
            name: baseline.id.test_name.clone(),
            original_hash: baseline.value_hash,
            optimized_hash: candidate.value_hash,
        });
    }
    if !unobserved.is_empty() {
        return Err(ObligationError::Opt(format!(
            "proposal has no test observation for definitions: {}",
            unobserved.into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    evaluate_translation_obligation_with_authority(
        store,
        candidate_manifest,
        &TranslationObservation {
            modules: observed_modules,
            original_tests: original_tests
                .iter()
                .map(original_test_observation)
                .collect(),
            optimized_tests,
        },
        frontend,
        limits,
    )
}
