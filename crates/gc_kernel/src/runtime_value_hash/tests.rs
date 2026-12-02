use super::*;
use crate::{Apply, EvalCtx, SealId, eval_module, eval_module_compiled};
use gc_coreform::{TermOrdKey, parse_module};

const LIMITS: RuntimeValueHashLimits = RuntimeValueHashLimits {
    max_nodes: 10_000,
    max_encoded_bytes: 1_000_000,
    max_pending_frames: 256,
};

fn digest(value: &Value) -> [u8; 32] {
    runtime_value_hash(value, LIMITS).expect("bounded test runtime value")
}

fn evaluate(source: &str, compiled: bool) -> Value {
    let forms = parse_module(source).expect("identity fixture is valid source");
    let mut ctx = EvalCtx::new();
    let mut env = Env::empty();
    if compiled {
        eval_module_compiled(&mut ctx, &mut env, &forms)
    } else {
        eval_module(&mut ctx, &mut env, &forms)
    }
    .expect("evaluate identity fixture")
}

fn invoke(closure: &Value, input: i64) -> String {
    closure
        .clone()
        .apply(&mut EvalCtx::new(), Value::int(input))
        .expect("apply identity fixture")
        .debug_repr()
}

#[test]
fn integer_wire_encoding_and_limits_have_an_independent_oracle() {
    let mut term_bytes = b"GCvalue-v0.3\0term\0".to_vec();
    term_bytes.extend([2, 1]);
    term_bytes.extend(1u64.to_le_bytes());
    term_bytes.extend(7u32.to_le_bytes());
    let mut value_bytes = b"GCvalue-v0.3\0value\0".to_vec();
    value_bytes.push(0);
    value_bytes.extend(blake3::hash(&term_bytes).as_bytes());
    let expected = *blake3::hash(&value_bytes).as_bytes();
    let value = Value::int(7);
    let exact = RuntimeValueHashLimits {
        max_nodes: 2,
        max_encoded_bytes: (term_bytes.len() + value_bytes.len()) as u64,
        max_pending_frames: 1,
    };
    assert_eq!(runtime_value_hash(&value, exact).unwrap(), expected);
    assert_eq!(digest(&Value::data(Term::Int(7.into()))), expected);
    for (short, dimension) in [
        (
            RuntimeValueHashLimits {
                max_nodes: 1,
                ..exact
            },
            "runtime-hash-nodes",
        ),
        (
            RuntimeValueHashLimits {
                max_encoded_bytes: exact.max_encoded_bytes - 1,
                ..exact
            },
            "runtime-hash-bytes",
        ),
        (
            RuntimeValueHashLimits {
                max_pending_frames: 0,
                ..exact
            },
            "runtime-hash-frames",
        ),
    ] {
        let error = runtime_value_hash(&value, short).unwrap_err();
        let resource = error.resource_limit.expect("structured hash limit");
        assert_eq!(resource.dimension, dimension);
        assert_eq!(resource.observed, resource.limit + 1);
    }
}

#[test]
fn equivalent_captures_match_across_tiers_and_different_captures_do_not_alias() {
    let one = "(let ((held 1)) (fn (ignored) held))";
    let equivalent = "(let ((unused 99) (held 1)) (fn (ignored) held))";
    let two = "(let ((held 2)) (fn (ignored) held))";
    let reference_one = evaluate(one, false);
    let reference_two = evaluate(two, false);
    let compiled_one = evaluate(equivalent, true);
    let compiled_two = evaluate(two, true);
    assert_eq!(invoke(&reference_one, 0), "1");
    assert_eq!(invoke(&compiled_one, 0), "1");
    assert_eq!(invoke(&reference_two, 0), "2");
    assert_eq!(invoke(&compiled_two, 0), "2");
    assert_eq!(digest(&reference_one), digest(&compiled_one));
    assert_eq!(digest(&reference_two), digest(&compiled_two));
    assert_ne!(digest(&compiled_one), digest(&compiled_two));
}

#[test]
fn live_recursive_module_scopes_hash_by_structure() {
    let source = "(def recur (fn (n) (if (prim int/eq? n 0) 7 (recur (prim int/sub n 1))))) recur";
    let reference = evaluate(source, false);
    let compiled = evaluate(source, true);
    assert_eq!(invoke(&reference, 3), "7");
    assert_eq!(invoke(&compiled, 3), "7");
    assert_eq!(digest(&reference), digest(&compiled));
    assert_eq!(digest(&reference), digest(&evaluate(source, false)));
    assert_ne!(
        digest(&reference),
        digest(&evaluate(&source.replace(" 7 ", " 8 "), true))
    );
}

#[test]
fn live_binding_graph_does_not_expand_shared_dependency_paths() {
    let mut source = String::from("(def leaf (fn (x) 7))\n");
    let mut dependency = String::from("leaf");
    for depth in 0..12 {
        use std::fmt::Write;
        writeln!(source, "(def left{depth} (fn (x) ({dependency} x)))").unwrap();
        writeln!(source, "(def right{depth} (fn (x) ({dependency} x)))").unwrap();
        writeln!(
            source,
            "(def join{depth} (fn (x) (prim int/add (left{depth} x) (right{depth} x))))"
        )
        .unwrap();
        dependency = format!("join{depth}");
    }
    source.push_str(&dependency);

    let reference = evaluate(&source, false);
    let compiled = evaluate(&source, true);
    let old = runtime_value_hash(&reference, LIMITS).unwrap_err();
    assert_eq!(old.resource_limit.unwrap().dimension, "runtime-hash-nodes");
    let current = |value: &Value| runtime_value_graph_hash(value, LIMITS).unwrap();
    assert_eq!(current(&reference), current(&compiled));
    let changed = evaluate(&source.replace("(fn (x) 7)", "(fn (x) 8)"), true);
    assert_ne!(current(&compiled), current(&changed));
}

#[test]
fn graph_ordinals_bind_live_aliases_independently_of_allocation() {
    let source = "(def held 7) (fn (ignored) held)";
    let pair = |left, right| Value::vector([left, right].into_iter().collect());
    let shared_reference = evaluate(source, false);
    let shared_compiled = evaluate(source, true);
    let aliased = pair(shared_reference.clone(), shared_reference);
    let copied = pair(evaluate(source, false), evaluate(source, false));
    let current = |value: &Value| runtime_value_graph_hash(value, LIMITS).unwrap();
    // Independently encoded Python/BLAKE3 vectors for the same pair of closures.
    let expanded =
        blake3::Hash::from_hex("ab2f990ee5a666ca5ec5458a73ecdb78b12a97de540c5ce83833e609b9b63344")
            .unwrap();
    let graph =
        blake3::Hash::from_hex("38e8a76faa6c593bcd32216b2c7343c740312f459b01ec85a9cd2989c7a9c9a3")
            .unwrap();
    assert_eq!(digest(&aliased), *expanded.as_bytes());
    assert_eq!(current(&aliased), *graph.as_bytes());
    assert_eq!(
        current(&aliased),
        current(&pair(shared_compiled.clone(), shared_compiled))
    );
    assert_eq!(
        current(&copied),
        current(&pair(evaluate(source, true), evaluate(source, true)))
    );
    assert_ne!(current(&aliased), current(&copied));
}

#[test]
fn module_identity_tracks_only_the_live_bindings_the_closure_uses() {
    let source = "(def used 1) (def unused 99) (fn (ignored) used)";
    let forms = parse_module(source).expect("live module fixture");
    let mut instances = Vec::new();
    for compiled in [false, true] {
        let mut ctx = EvalCtx::new();
        let mut env = Env::empty();
        let closure = if compiled {
            eval_module_compiled(&mut ctx, &mut env, &forms)
        } else {
            eval_module(&mut ctx, &mut env, &forms)
        }
        .expect("live module fixture");
        let before = digest(&closure);
        env.set_local("unused", Value::int(123));
        assert_eq!(digest(&closure), before);
        env.set_local("used", Value::int(2));
        assert_eq!(invoke(&closure, 0), "2");
        assert_ne!(digest(&closure), before);
        instances.push(digest(&closure));
    }
    assert_eq!(instances[0], instances[1]);
}

#[test]
fn nested_term_keys_and_values_keep_their_lossless_identity() {
    let data = |term| Value::data(Term::Pair(Box::new(Term::Nil), Box::new(term)));
    assert_ne!(
        digest(&data(Term::Bool(true))),
        digest(&data(Term::symbol("true")))
    );

    let map = |key, value| Value::map([(TermOrdKey(key), value)].into_iter().collect());
    let bool_key = map(Term::Bool(true), Value::int(7));
    let symbol_key = map(Term::symbol("true"), Value::int(7));
    assert_ne!(digest(&bool_key), digest(&symbol_key));

    let vector = |values: Vec<Value>| Value::vector(values.into_iter().collect());
    let repeated = vector(vec![bool_key.clone(), bool_key]);
    let copied = vector(vec![
        map(Term::Bool(true), Value::int(7)),
        map(Term::Bool(true), Value::int(7)),
    ]);
    assert_eq!(digest(&repeated), digest(&copied));
}

#[test]
fn contract_override_values_and_effect_continuations_are_bound() {
    let request = |source: &str| {
        let continuation = evaluate(source, true);
        Value::effect_request(EffectRequest {
            op: "io/fs::read".into(),
            payload: Term::Nil,
            k: Box::new(continuation),
        })
    };
    let wrapped = |value| {
        Value::contract(Contract {
            handler: Value::data(Term::Nil),
            proto: None,
            meta: Value::data(Term::Nil),
            overrides: [("replacement".into(), Value::perform_effect(value))].into(),
            shape_id: [1; 32],
            contract_id: [2; 32],
        })
    };
    let one = wrapped(request("(let ((held 1)) (fn (ignored) held))"));
    let two = wrapped(request("(let ((held 2)) (fn (ignored) held))"));
    assert_ne!(digest(&one), digest(&two));
}

#[test]
fn deeply_boxed_wrappers_fail_at_the_budget_without_recursing() {
    let mut value = Value::int(7);
    for _ in 0..8_192 {
        value = Value::Sealed {
            token: SealId(42),
            payload: Box::new(value),
        };
    }
    let error = runtime_value_hash(
        &value,
        RuntimeValueHashLimits {
            max_nodes: 128,
            ..LIMITS
        },
    )
    .unwrap_err();
    let resource = error.resource_limit.expect("bounded wrapper traversal");
    assert_eq!(resource.dimension, "runtime-hash-nodes");
    assert_eq!(resource.observed, 129);
    while let Value::Sealed { payload, .. } = value {
        value = *payload;
    }
}
