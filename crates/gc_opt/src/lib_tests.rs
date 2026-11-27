use gc_coreform::{Term, canonicalize_module, parse_module, print_module};

use super::{
    OptimizeCommandError, optimize_command_pipeline, optimize_module, optimize_module_with_report,
    stage1_pipeline, stage1_validation_report,
};

#[test]
fn folds_int_prim_constants() {
    let src = r#"
            (def x (prim int/add 1 2))
            x
        "#;
    let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
    let opt = optimize_module(&forms);
    let opt = canonicalize_module(opt).unwrap();

    // Find (def x <expr>) and check it became 3.
    let def = opt
        .iter()
        .find(|t| {
            t.as_proper_list().is_some_and(|xs| {
                xs.len() == 3
                    && matches!(xs[0], Term::Symbol(s) if s == "def")
                    && matches!(xs[1], Term::Symbol(s) if s == "x")
            })
        })
        .expect("def x");
    let xs = def.as_proper_list().unwrap();
    assert!(matches!(xs[2], Term::Int(i) if i == &3.into()));
}

#[test]
fn does_not_optimize_inside_quote() {
    let src = r#"
            (def x '(prim int/add 1 2))
            x
        "#;
    let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
    let opt = optimize_module(&forms);
    let opt = canonicalize_module(opt).unwrap();

    let def = opt
        .iter()
        .find(|t| {
            t.as_proper_list().is_some_and(|xs| {
                xs.len() == 3
                    && matches!(xs[0], Term::Symbol(s) if s == "def")
                    && matches!(xs[1], Term::Symbol(s) if s == "x")
            })
        })
        .expect("def x");
    let xs = def.as_proper_list().unwrap();
    // Still a (quote ...) term, not folded to 3.
    assert!(
        matches!(xs[2].as_proper_list(), Some(q) if q.len() == 2 && matches!(q[0], Term::Symbol(s) if s == "quote"))
    );
}

#[test]
fn egg_optimizer_eliminates_identities_deterministically() {
    let src = r#"
          (def x (prim int/add 0 (prim int/add 42 0)))
          x
        "#;
    let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
    let (opt1, r1) = optimize_module_with_report(&forms);
    let (opt2, r2) = optimize_module_with_report(&forms);
    assert_eq!(
        print_module(&canonicalize_module(opt1.clone()).unwrap()),
        print_module(&canonicalize_module(opt2.clone()).unwrap())
    );
    assert!(r1.stats.egg_runs > 0);
    assert_eq!(r1.stats.egg_runs, r2.stats.egg_runs);

    let opt = canonicalize_module(opt1).unwrap();
    let def = opt
        .iter()
        .find(|t| {
            t.as_proper_list().is_some_and(|xs| {
                xs.len() == 3
                    && matches!(xs[0], Term::Symbol(s) if s == "def")
                    && matches!(xs[1], Term::Symbol(s) if s == "x")
            })
        })
        .expect("def x");
    let xs = def.as_proper_list().unwrap();
    assert_eq!(xs[2], &Term::Int(42.into()));
}

#[test]
fn stage1_validation_reports_ok_for_pure_equivalent_module() {
    let src = r#"
          (def x (prim int/add 0 (prim int/add 41 1)))
          x
        "#;
    let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
    let out = stage1_pipeline(&forms).expect("stage1 pipeline");
    assert!(
        out.gate_report.ok,
        "expected gate ok: {:?}",
        out.gate_report
    );
    assert!(out.gate_report.original_value_hash.is_some());
    assert!(out.gate_report.transformed_value_hash.is_some());
}

#[test]
fn stage1_validation_fails_for_effectful_module() {
    let src = r#"
          (core/effect::perform
            'sys/time::now
            nil
            (fn (t) (core/effect::pure t)))
        "#;
    let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
    let gate = stage1_validation_report(&forms, &forms);
    assert!(!gate.ok);
    assert!(
        gate.errors
            .iter()
            .any(|e| e.contains("effect program produced")),
        "expected effect-related gate error, got {:?}",
        gate.errors
    );
}

#[test]
fn stage1_validates_each_side_under_its_own_step_budget() {
    use super::stage1_validation_report_with_limits;
    use gc_kernel::{EvalCtx, MemLimits, StepLimit, eval_module};

    let original = parse_module("(prim int/add 20 22)").unwrap();
    let folded = parse_module("42").unwrap();
    let mut reference = EvalCtx::new();
    let mut env = gc_prelude::build_prelude(&mut reference).env;
    eval_module(&mut reference, &mut env, &original).unwrap();
    let boundary = reference.steps;
    let compare = |before: &[Term], after: &[Term], steps| {
        stage1_validation_report_with_limits(
            before,
            after,
            StepLimit::Limit(steps),
            MemLimits::default(),
        )
    };
    for allowed in [boundary, boundary + 1] {
        assert!(compare(&original, &original, allowed).accepts_transform(true));
    }
    for (before, after, sides) in [
        (&original, &folded, vec!["original"]),
        (&folded, &original, vec!["transformed"]),
        (&original, &original, vec!["original", "transformed"]),
    ] {
        let gate = compare(before, after, boundary - 1);
        assert!(!gate.accepts_transform(false));
        assert!(!gate.ok);
        let expected: Vec<_> = sides.iter().map(|side| serde_json::json!({
            "side":side,"kind":"step-limit","dimension":"steps","observed":boundary,"limit":boundary-1
        })).collect();
        assert_eq!(gate.resource_exhaustion_json(), serde_json::json!(expected));
    }
}

#[test]
fn stage1_records_memory_exhaustion_even_when_identical_forms_fail() {
    use super::stage1_validation_report_with_limits;
    use gc_kernel::{MemLimits, StepLimit};
    let forms = parse_module(r#"(prim str/len (prim str/repeat "x" 4))"#).unwrap();
    let folded = parse_module("4").unwrap();
    let compare = |before: &[Term], after: &[Term], limit| {
        stage1_validation_report_with_limits(
            before,
            after,
            StepLimit::Unlimited,
            MemLimits {
                max_string_len: Some(limit),
                ..Default::default()
            },
        )
    };
    for limit in [4, 5] {
        assert!(compare(&forms, &forms, limit).accepts_transform(true));
    }
    for (before, after, sides) in [
        (&forms, &folded, vec!["original"]),
        (&folded, &forms, vec!["transformed"]),
        (&forms, &forms, vec!["original", "transformed"]),
    ] {
        let gate = compare(before, after, 3);
        assert!(!gate.accepts_transform(false));
        let expected: Vec<_> = sides.iter().map(|side| serde_json::json!({
            "side":side,"kind":"memory-limit","dimension":"string-len","observed":4,"limit":3
        })).collect();
        assert_eq!(gate.resource_exhaustion_json(), serde_json::json!(expected));
    }
}

#[test]
fn stage2_success_for_a_different_program_cannot_authorize_publication() {
    let original = vec![Term::Bool(false)];
    let transformed = vec![Term::Bool(true)];
    assert!(super::stage2_validation_report(&transformed).ok);
    let candidate = super::Stage1PipelineOutcome {
        gate_report: stage1_validation_report(&original, &transformed),
        transformed_forms: transformed,
        optimize_report: Default::default(),
    };
    for explicit_stage1 in [false, true] {
        for explicit_stage2 in [false, true] {
            for emit_wasm in [false, true] {
                let result = super::finish_optimize_command(
                    candidate.clone(),
                    explicit_stage1,
                    explicit_stage2,
                    emit_wasm,
                );
                assert!(matches!(result, Err(OptimizeCommandError::Stage1Gate(_))));
            }
        }
    }
}

#[test]
fn changed_effect_programs_require_matching_observed_identities() {
    let forms = |s| canonicalize_module(parse_module(s).unwrap()).unwrap();
    let original = forms("(core/effect::pure (prim int/add 1 2))");
    let same = forms("(core/effect::pure 3)");
    let other = forms("(core/effect::pure 4)");
    let matched = stage1_validation_report(&original, &same);
    assert!(matched.accepts_transform(false));
    assert!(!matched.accepts_transform(true));
    let different = stage1_validation_report(&original, &other);
    assert!(!different.accepts_transform(false));
    assert!(
        different
            .errors
            .iter()
            .any(|e| e.contains("effect program identity mismatch"))
    );
    assert!(!stage1_validation_report(&original, &forms("3")).accepts_transform(false));
    assert!(
        !stage1_validation_report(&forms("missing-a"), &forms("missing-b"))
            .accepts_transform(false)
    );
}

#[test]
fn emitted_wasm_requires_successful_translation_validation() {
    let forms =
        canonicalize_module(parse_module("(prim int/add 9223372036854775807 1)").expect("parse"))
            .expect("canonicalize");

    let err = optimize_command_pipeline(&forms, false, false, true)
        .expect_err("overflow-divergent Wasm must not be emitted");
    match err {
        OptimizeCommandError::Stage2Gate(report) => {
            assert!(!report.ok);
            assert!(
                report
                    .errors
                    .iter()
                    .any(|error| error.contains("i64 range") || error.contains("hash mismatch")),
                "unexpected report: {report:?}"
            );
        }
        other => panic!("expected stage2 gate rejection, got {other:?}"),
    }
}
