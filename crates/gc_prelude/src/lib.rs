mod prelude;
mod selfhost_coreform_v1;

#[cfg(all(feature = "embedded-bootstrap", not(debug_assertions), not(test)))]
compile_error!(
    "feature `embedded-bootstrap` is development-only and cannot be enabled in release builds"
);

pub use prelude::{Prelude, build_prelude};
pub use selfhost_coreform_v1::{
    BOOTSTRAP_PROFILE_ID, SELFHOST_TOOLCHAIN_ARTIFACT_KIND, SELFHOST_TOOLCHAIN_ARTIFACT_VERSION,
    SelfhostBootstrapMode, embedded_bootstrap_available, load_selfhost_coreform_toolchain_v1,
    load_selfhost_coreform_toolchain_v1_from_artifact,
    load_selfhost_coreform_toolchain_v1_from_artifact_source,
    load_selfhost_coreform_toolchain_v1_with_mode, selfhost_coreform_toolchain_v1_sources,
    set_bootstrap_runtime_profile_parity_harness, without_disk_compiled_cache,
};

#[cfg(test)]
mod tests {
    use gc_coreform::{Term, TermOrdKey, canonicalize_module, parse_module};
    use gc_kernel::{
        Apply, EffectProgram, EvalCtx, RuntimeHashProfile, RuntimeValueHashLimits, Value,
        eval_module, eval_module_compiled,
    };

    use super::build_prelude;

    fn value_is_int(value: &Value, expected: i64) -> bool {
        matches!(value.to_plain_term(), Some(Term::Int(n)) if n == expected.into())
    }

    #[test]
    fn protocol_seals_are_unforgeable_by_user_code() {
        let src = r#"
            (def tok (seal))
            (def fake (seal 123 tok))
            (def real (core/protocol::error 456))
            {
              :fake? (core/protocol::is-error fake)
              :fake-un (core/protocol::unerror fake)
              :real? (core/protocol::is-error real)
              :real-un (core/protocol::unerror real)
            }
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::Map(m) = v else {
            panic!("expected map, got {}", v.debug_repr());
        };
        let fakeq = m
            .get(&TermOrdKey(Term::Symbol(":fake?".to_string())))
            .unwrap();
        assert!(matches!(fakeq.as_data(), Some(Term::Bool(false))));

        let fake_un = m
            .get(&TermOrdKey(Term::Symbol(":fake-un".to_string())))
            .unwrap();
        assert!(matches!(fake_un.as_data(), Some(Term::Nil)));

        let realq = m
            .get(&TermOrdKey(Term::Symbol(":real?".to_string())))
            .unwrap();
        assert!(matches!(realq.as_data(), Some(Term::Bool(true))));

        let real_un = m
            .get(&TermOrdKey(Term::Symbol(":real-un".to_string())))
            .unwrap();
        assert!(matches!(real_un.as_data(), Some(Term::Int(i)) if i == &456.into()));
    }

    #[test]
    fn contracts_dispatch_and_explain_follow_proto_chain() {
        let src = r#"
            (def msg (core/msg::make 'foo/bar::x nil))

            (def base
              (core/contract::extend
                core/contract::genesis
                {foo/bar::x (fn (m) 10)}
                {}))

            (def c1 (core/contract::extend base {} {}))
            (def r1 (core/contract::dispatch c1 msg))

            (def c2
              (core/contract::extend
                base
                {foo/bar::x (fn (m) 20)}
                {}))
            (def r2 (core/contract::dispatch c2 msg))

            (def tr (core/contract::explain c1 msg))

            { :r1 r1 :r2 r2 :tr tr }
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::Map(m) = v else {
            panic!("expected map, got {}", v.debug_repr());
        };
        let r1 = m.get(&TermOrdKey(Term::Symbol(":r1".to_string()))).unwrap();
        assert!(matches!(r1.as_data(), Some(Term::Int(i)) if i == &10.into()));

        let r2 = m.get(&TermOrdKey(Term::Symbol(":r2".to_string()))).unwrap();
        assert!(matches!(r2.as_data(), Some(Term::Int(i)) if i == &20.into()));

        let tr = m.get(&TermOrdKey(Term::Symbol(":tr".to_string()))).unwrap();
        let Some(Term::Map(tm)) = tr.as_data() else {
            panic!("expected trace map datum, got {}", tr.debug_repr());
        };
        let Term::Vector(steps) = tm
            .get(&TermOrdKey(Term::Symbol(":steps".to_string())))
            .unwrap()
        else {
            panic!("trace missing :steps");
        };
        assert_eq!(steps.len(), 2, "expected c1 then base");
    }

    #[test]
    fn versioned_contract_identity_binds_captures_across_evaluators() {
        let limits = RuntimeValueHashLimits {
            max_nodes: 10_000,
            max_encoded_bytes: 1_000_000,
            max_pending_frames: 256,
        };
        let key = |name: &str| TermOrdKey(Term::symbol(name));
        let observe = |capture: i64, compiled, profile| {
            let source = format!(
                "(let ((retained {capture})
                      (contract (core/contract::extend core/contract::genesis
                          {{foo/bar::x (fn (message) retained)}} {{}})))
                    (core/contract::explain contract (core/msg::make 'foo/bar::x nil)))"
            );
            let forms = canonicalize_module(parse_module(&source).unwrap()).unwrap();
            let mut ctx = EvalCtx::new();
            ctx.set_runtime_hash_profile(profile);
            let mut env = build_prelude(&mut ctx).env;
            let trace = if compiled {
                eval_module_compiled(&mut ctx, &mut env, &forms)
            } else {
                eval_module(&mut ctx, &mut env, &forms)
            }
            .unwrap();
            let Some(Term::Map(trace)) = trace.as_data() else {
                panic!("expected a contract trace");
            };
            assert_eq!(trace.get(&key(":result")), Some(&Term::Int(capture.into())));
            let Some(Term::Vector(steps)) = trace.get(&key(":steps")) else {
                panic!("expected contract trace steps");
            };
            let Term::Map(first) = &steps[0] else {
                panic!("expected a contract trace step");
            };
            (
                first[&key(":contract-id")].clone(),
                first[&key(":shape-id")].clone(),
            )
        };

        let [archived, current] = [
            RuntimeHashProfile::StructuralV03(limits),
            RuntimeHashProfile::StructuralV04(limits),
        ]
        .map(|profile| {
            let one = observe(1, false, profile);
            let two = observe(2, false, profile);
            assert_eq!(one, observe(1, true, profile));
            assert_eq!(two, observe(2, true, profile));
            assert_ne!(one.0, two.0);
            assert_eq!(one.1, two.1);
            one
        });
        assert_ne!(archived.0, current.0);
        assert_eq!(archived.1, current.1);

        let legacy = RuntimeHashProfile::LegacyV02;
        let legacy_one = observe(1, true, legacy);
        assert_eq!(legacy_one, observe(2, true, legacy));
        assert_eq!(
            legacy_one.0,
            Term::Str("e5f856bd7c1d62b3fa881e149195f3ba5132ca70cced9a27667faebc544e3016".into())
        );
        assert_eq!(legacy_one.1, current.1);
    }

    #[test]
    fn contract_explain_includes_stable_step_fields_and_semantics() {
        let src = r#"
            (def msg (core/msg::make 'foo/bar::x nil))

            (def base
              (core/contract::extend
                core/contract::genesis
                {foo/bar::x (fn (m) 10)}
                {}))

            (def c1 (core/contract::extend base {} {}))
            (def tr1 (core/contract::explain c1 msg))

            (def c2
              (core/contract::extend
                base
                {foo/bar::x (fn (m) 20)}
                {}))
            (def tr2 (core/contract::explain c2 msg))

            { :tr1 tr1 :tr2 tr2 }
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::Map(m) = v else {
            panic!("expected map, got {}", v.debug_repr());
        };

        for (k, expect_steps, expect_result) in [(":tr1", 2usize, 10i64), (":tr2", 1usize, 20i64)] {
            let tr = m.get(&TermOrdKey(Term::Symbol(k.to_string()))).unwrap();
            let Some(Term::Map(tm)) = tr.as_data() else {
                panic!("expected trace map datum, got {}", tr.debug_repr());
            };
            assert!(matches!(
                tm.get(&TermOrdKey(Term::Symbol(":op".to_string()))),
                Some(Term::Symbol(s)) if s == "foo/bar::x"
            ));

            let Term::Vector(steps) = tm
                .get(&TermOrdKey(Term::Symbol(":steps".to_string())))
                .expect("trace missing :steps")
            else {
                panic!("trace :steps must be vector");
            };
            assert_eq!(steps.len(), expect_steps);

            for (i, st) in steps.iter().enumerate() {
                let Term::Map(sm) = st else {
                    panic!("step must be map")
                };
                let cid = match sm.get(&TermOrdKey(Term::Symbol(":contract-id".to_string()))) {
                    Some(Term::Str(s)) => s.as_str(),
                    _ => panic!("step missing :contract-id"),
                };
                assert_eq!(cid.len(), 64, "contract-id must be 32-byte hex");

                let sid = match sm.get(&TermOrdKey(Term::Symbol(":shape-id".to_string()))) {
                    Some(Term::Str(s)) => s.as_str(),
                    _ => panic!("step missing :shape-id"),
                };
                assert_eq!(sid.len(), 64, "shape-id must be 32-byte hex");

                let ov = match sm.get(&TermOrdKey(Term::Symbol(":override".to_string()))) {
                    Some(Term::Bool(b)) => *b,
                    _ => panic!("step missing :override"),
                };
                let unhandled = match sm.get(&TermOrdKey(Term::Symbol(":unhandled".to_string()))) {
                    Some(Term::Bool(b)) => *b,
                    _ => panic!("step missing :unhandled"),
                };
                let has_proto = match sm.get(&TermOrdKey(Term::Symbol(":has-proto".to_string()))) {
                    Some(Term::Bool(b)) => *b,
                    _ => panic!("step missing :has-proto"),
                };

                // Semantics: when there are 2 steps, the first step is a miss (unhandled) that
                // delegates to proto; the last step handles it.
                if expect_steps == 2 {
                    if i == 0 {
                        assert!(!ov);
                        assert!(unhandled);
                        assert!(has_proto);
                    } else {
                        assert!(ov);
                        assert!(!unhandled);
                    }
                } else {
                    assert!(ov);
                    assert!(!unhandled);
                    assert!(has_proto);
                }
            }

            let res = tm
                .get(&TermOrdKey(Term::Symbol(":result".to_string())))
                .expect("trace missing :result");
            assert!(matches!(res, Term::Int(i) if i == &expect_result.into()));
        }
    }

    #[test]
    fn runtime_contract_shape_and_value_identities_have_separate_domains() {
        let src = r#"
            (def msg-x (core/msg::make 'foo/bar::x nil))
            (def msg-y (core/msg::make 'foo/bar::y nil))
            (def c1
              (core/contract::extend
                core/contract::genesis
                {foo/bar::x (fn (_) 10)}
                {:label "one"}))
            (def c1-again
              (core/contract::extend
                core/contract::genesis
                {foo/bar::x (fn (_) 10)}
                {:label "one"}))
            (def c2
              (core/contract::extend
                core/contract::genesis
                {foo/bar::x (fn (_) 20)}
                {:label "two"}))
            (def c3
              (core/contract::extend
                core/contract::genesis
                {foo/bar::y (fn (_) 10)}
                {:label "one"}))
            {:shape-1 (core/contract::shape c1)
             :shape-1-again (core/contract::shape c1-again)
             :shape-2 (core/contract::shape c2)
             :shape-3 (core/contract::shape c3)
             :trace-1 (core/contract::explain c1 msg-x)
             :trace-1-again (core/contract::explain c1-again msg-x)
             :trace-2 (core/contract::explain c2 msg-x)
             :trace-3 (core/contract::explain c3 msg-y)}
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;
        let Value::Map(result) = eval_module(&mut ctx, &mut env, &forms).unwrap() else {
            panic!("expected identity result map")
        };

        let string = |key: &str| match result
            .get(&TermOrdKey(Term::Symbol(key.to_string())))
            .and_then(Value::as_data)
        {
            Some(Term::Str(value)) => value.clone(),
            other => panic!("{key} must be a string datum, got {other:?}"),
        };
        let contract_id = |key: &str| {
            let Some(Term::Map(trace)) = result
                .get(&TermOrdKey(Term::Symbol(key.to_string())))
                .and_then(Value::as_data)
            else {
                panic!("{key} must be a trace map")
            };
            let Some(Term::Vector(steps)) =
                trace.get(&TermOrdKey(Term::Symbol(":steps".to_string())))
            else {
                panic!("{key} must contain trace steps")
            };
            let Some(Term::Map(first)) = steps.first() else {
                panic!("{key} must contain a first trace step")
            };
            let Some(Term::Str(identity)) =
                first.get(&TermOrdKey(Term::Symbol(":contract-id".to_string())))
            else {
                panic!("{key} first step must contain a contract identity")
            };
            identity.clone()
        };

        let shape_1 = string(":shape-1");
        assert_eq!(shape_1, string(":shape-1-again"));
        assert_eq!(shape_1, string(":shape-2"));
        assert_ne!(shape_1, string(":shape-3"));
        let id_1 = contract_id(":trace-1");
        assert_eq!(id_1, contract_id(":trace-1-again"));
        assert_ne!(id_1, contract_id(":trace-2"));
        assert_ne!(id_1, contract_id(":trace-3"));
    }

    #[test]
    fn embedded_prelude_wrappers_work() {
        let src = r#"
            (core/int::add 1 2)
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        assert!(value_is_int(&v, 3));
    }

    #[test]
    fn coreform_bootstrap_api_fmt_and_hash_match_rust() {
        let src = r#"
            (def t (quote {:b 2 :a 1}))
            {
              :ht (core/coreform::hash-term t)
              :pt (core/coreform::print-term t)
            }
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::Map(m) = v else {
            panic!("expected map, got {}", v.debug_repr());
        };

        let ht = match m.get(&TermOrdKey(Term::Symbol(":ht".to_string()))).unwrap() {
            Value::Data(t) => match t.as_ref() {
                Term::Str(s) => s.clone(),
                _ => panic!(
                    "expected :ht string, got {}",
                    Value::Data(t.clone()).debug_repr()
                ),
            },
            other => panic!("expected :ht string, got {}", other.debug_repr()),
        };
        let pt = match m.get(&TermOrdKey(Term::Symbol(":pt".to_string()))).unwrap() {
            Value::Data(t) => match t.as_ref() {
                Term::Str(s) => s.clone(),
                _ => panic!(
                    "expected :pt string, got {}",
                    Value::Data(t.clone()).debug_repr()
                ),
            },
            other => panic!("expected :pt string, got {}", other.debug_repr()),
        };

        let t = Term::Map(
            [
                (
                    TermOrdKey(Term::Symbol(":a".to_string())),
                    Term::Int(1.into()),
                ),
                (
                    TermOrdKey(Term::Symbol(":b".to_string())),
                    Term::Int(2.into()),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let want_ht = {
            let h = gc_coreform::hash_term(&t);
            let mut s = String::new();
            for b in h {
                s.push_str(&format!("{b:02x}"));
            }
            s
        };
        let want_pt = gc_coreform::print_term(&t);
        assert_eq!(ht, want_ht);
        assert_eq!(pt, want_pt);
    }

    #[test]
    fn coreform_bootstrap_api_fmt_module_matches_rust() {
        let messy = r#"
            (def x   1)
            (def y (fn (a b) a))
            (y x 2)
        "#;
        let src = format!(
            r#"
            (core/coreform::fmt-module "{s}")
        "#,
            // Keep the test source simple: embed as a CoreForm string literal.
            s = messy
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        );
        let forms = canonicalize_module(parse_module(&src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let got = match v.as_data() {
            Some(Term::Str(s)) => s.clone(),
            _ => panic!("expected string, got {}", v.debug_repr()),
        };

        let want = {
            let p = gc_coreform::parse_module(messy).unwrap();
            let c = gc_coreform::canonicalize_module(p).unwrap();
            gc_coreform::print_module(&c)
        };
        assert_eq!(got, want);
    }

    #[test]
    fn effect_bind_chains_continuations() {
        let src = r#"
            (def prog
              (core/effect::bind
                (core/effect::perform
                  'io/fs::read
                  {:path "x"}
                  (fn (b) (core/effect::pure b)))
                (fn (b) (core/effect::pure (prim bytes/len b)))))
            prog
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let prog = eval_module(&mut ctx, &mut env, &forms).unwrap();

        let Value::EffectProgram(p) = prog else {
            panic!("expected effect program, got {}", prog.debug_repr());
        };
        let EffectProgram::Perform { request } = p.as_ref() else {
            panic!("expected perform");
        };

        let tok = ctx.protocol.unwrap().effect;
        let Value::Sealed { token, payload } = request.as_ref() else {
            panic!("expected sealed request");
        };
        assert_eq!(*token, tok);

        let Value::EffectRequest(req) = payload.as_ref() else {
            panic!("expected effect request payload");
        };
        let k = req.k.clone();

        let resp = Value::data(Term::Bytes(vec![1, 2, 3, 4].into()));
        let next = (*k).clone().apply(&mut ctx, resp).unwrap();
        let Value::EffectProgram(p2) = next else {
            panic!("expected effect program");
        };
        let EffectProgram::Pure(v) = p2.as_ref() else {
            panic!("expected pure");
        };
        assert!(value_is_int(v.as_ref(), 4));
    }

    #[test]
    fn foundation_list_utilities_work_and_validate_proper_lists() {
        let src = r#"
            (def xs (quote (1 2 3)))
            (def ys (quote (4 5)))
            (def imp (prim pair/cons 1 2))

            {
              :len (core/list::len xs)
              :rev (core/list::reverse xs)
              :app (core/list::append xs ys)
              :map (core/list::map xs (fn (x) (core/int::add x 1)))
              :fil (core/list::filter xs (fn (x) (core/int::lt? 1 x)))
              :sum (core/list::foldl xs 0 (fn (acc x) (core/int::add acc x)))
              :bad (core/list::len imp)
            }
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::Map(m) = v else {
            panic!("expected map, got {}", v.debug_repr());
        };

        assert!(matches!(
            m.get(&TermOrdKey(Term::symbol(":len"))),
            Some(v) if value_is_int(v, 3)
        ));
        assert!(matches!(
            m.get(&TermOrdKey(Term::symbol(":sum"))),
            Some(v) if value_is_int(v, 6)
        ));

        let want_rev = parse_module("(quote (3 2 1))").unwrap();
        let want_rev = want_rev[0].clone();
        let want_rev = eval_module(&mut ctx, &mut env, &[want_rev]).unwrap();
        assert_eq!(
            m.get(&TermOrdKey(Term::symbol(":rev")))
                .unwrap()
                .debug_repr(),
            want_rev.debug_repr()
        );

        let want_app = parse_module("(quote (1 2 3 4 5))").unwrap();
        let want_app = want_app[0].clone();
        let want_app = eval_module(&mut ctx, &mut env, &[want_app]).unwrap();
        assert_eq!(
            m.get(&TermOrdKey(Term::symbol(":app")))
                .unwrap()
                .debug_repr(),
            want_app.debug_repr()
        );

        let want_map = parse_module("(quote (2 3 4))").unwrap();
        let want_map = want_map[0].clone();
        let want_map = eval_module(&mut ctx, &mut env, &[want_map]).unwrap();
        assert_eq!(
            m.get(&TermOrdKey(Term::symbol(":map")))
                .unwrap()
                .debug_repr(),
            want_map.debug_repr()
        );

        let want_fil = parse_module("(quote (2 3))").unwrap();
        let want_fil = want_fil[0].clone();
        let want_fil = eval_module(&mut ctx, &mut env, &[want_fil]).unwrap();
        assert_eq!(
            m.get(&TermOrdKey(Term::symbol(":fil")))
                .unwrap()
                .debug_repr(),
            want_fil.debug_repr()
        );

        let bad = m.get(&TermOrdKey(Term::symbol(":bad"))).unwrap();
        let p = ctx.protocol.expect("protocol tokens reserved");
        match bad {
            Value::Sealed { token, payload } => {
                assert_eq!(*token, p.error);
                let Some(Term::Map(pm)) = payload.as_ref().as_data() else {
                    panic!("expected error payload map");
                };
                assert!(matches!(
                    pm.get(&TermOrdKey(Term::symbol(":error/code"))),
                    Some(Term::Str(s)) if s == "core/type-error"
                ));
            }
            other => panic!("expected sealed error, got {}", other.debug_repr()),
        }
    }

    #[test]
    fn effect_catch_handles_error_values() {
        let src = r#"
            (def e (core/error::make2 "my-lib/boom" "boom"))
            (def p (core/effect::pure e))
            (def q (core/effect::catch p (fn (_err) (core/effect::pure 42))))
            q
        "#;
        let forms = canonicalize_module(parse_module(src).unwrap()).unwrap();
        let mut ctx = EvalCtx::new();
        let prelude = build_prelude(&mut ctx);
        let mut env = prelude.env;

        let v = eval_module(&mut ctx, &mut env, &forms).unwrap();
        let Value::EffectProgram(p) = v else {
            panic!("expected effect program, got {}", v.debug_repr());
        };
        let EffectProgram::Pure(v) = p.as_ref() else {
            panic!("expected pure");
        };
        assert!(matches!(v.as_ref().as_data(), Some(Term::Int(i)) if i == &42.into()));
    }
}
