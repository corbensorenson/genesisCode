use super::*;

// Frozen migration expectations, independent of the GenesisCode replacement map.
const RETIRED: &[(&str, &str)] = &[
    ("core/pkg::init", "core/pkg-low::init"),
    ("core/pkg::add", "core/pkg-low::add"),
    ("core/pkg::list", "core/pkg-low::list"),
    ("core/pkg::info", "core/pkg-low::info"),
    ("core/pkg::lock", "core/pkg-low::lock"),
    ("core/pkg::update", "core/pkg-low::update"),
    ("core/pkg::install", "core/pkg-low::install"),
    ("core/pkg::verify", "core/pkg-low::verify"),
    ("core/pkg::snapshot", "core/pkg-low::snapshot"),
    ("core/pkg::publish", "core/pkg-low::publish"),
    ("core/pkg::bridge", "core/pkg-low::bridge"),
    ("core/gpk::export", "core/gpk-low::export"),
    ("core/gpk::import", "core/gpk-low::import"),
    ("core/gc::plan", "core/gc-low::plan"),
    ("core/gc::run", "core/gc-low::run"),
    ("core/gc::pin", "core/gc-low::pin"),
    ("core/gc::unpin", "core/gc-low::unpin"),
    ("core/gc::purge", "core/gc-low::purge"),
    ("core/vcs::log", "core/vcs-low::log"),
    ("core/vcs::blame", "core/vcs-low::blame"),
    ("core/vcs::why", "core/vcs-low::why"),
    ("core/vcs::diff", "core/vcs-low::diff"),
    ("core/vcs::apply", "core/vcs-low::apply"),
    ("core/vcs::merge3", "core/vcs-low::merge3"),
    (
        "core/vcs::resolve-conflict",
        "core/vcs-low::resolve-conflict",
    ),
];

fn rejection(value: Value, context: &EvalCtx, scope: &str, old: &str, replacement: &str) {
    let error = plain_authority_result(value, context, scope)
        .expect_err("retired operation must produce the protocol ERROR seal");
    let text = error.to_string();
    assert!(text.contains("authority returned sealed ERROR"), "{text}");
    assert!(text.contains("core/policy/authority"), "{text}");
    assert!(
        text.contains(&format!(
            "legacy high-level op `{old}` is retired; use `{replacement}`"
        )),
        "{text}"
    );
}

fn operation_request(op: &str, denied: bool) -> Term {
    let raw = denied.then(|| {
        let mut table = toml::value::Table::new();
        table.insert("allow".to_string(), toml::Value::Boolean(false));
        toml::Value::Table(table)
    });
    request::term(
        op,
        &[op.to_string()],
        operation_override::term(op, raw.as_ref()).unwrap(),
        gfx::input(None),
        gpu::input(None, None),
        xr::input(None),
    )
}

#[test]
fn retired_policy_admission_is_shared_exact_and_differential() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let artifact = std::env::var_os("GENESIS_TEST_SELFHOST_ARTIFACT")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("selfhost/toolchain.gc"));
    let source =
        std::fs::read_to_string(root.join("selfhost/effect_policy_authority_v1.gc")).unwrap();
    let forms =
        gc_coreform::canonicalize_module(gc_coreform::parse_module(&source).unwrap()).unwrap();
    for engine in ["artifact", "treewalk", "compiled"] {
        let mut context = EvalCtx::with_step_limit(None);
        context.set_mem_limits(MemLimits {
            max_alloc_units: Some(POLICY_AUTHORITY_ALLOC_LIMIT),
            ..MemLimits::default()
        });
        let mut environment = build_prelude(&mut context).env;
        load_selfhost_coreform_toolchain_v1_with_mode(
            &mut context,
            &mut environment,
            SelfhostBootstrapMode::ArtifactOnly,
            Some(&artifact),
        )
        .unwrap();
        if engine == "treewalk" {
            gc_kernel::eval_module(&mut context, &mut environment, &forms).unwrap();
        } else if engine == "compiled" {
            let compiled = gc_kernel::compile_module(&forms).unwrap();
            gc_kernel::eval_compiled_module(&mut context, &mut environment, &compiled).unwrap();
        }
        context.steps = 0;
        context.step_limit = Some(POLICY_AUTHORITY_STEP_LIMIT);
        let inventory = environment
            .get("core/effects::policy-inventory-authority")
            .unwrap();
        let operation = environment.get("core/effects::policy-authority").unwrap();
        for &(old, replacement) in RETIRED {
            for in_override in [false, true] {
                let mut baseline = vec!["sys/time::now".to_string()];
                let mut overrides = vec!["custom/op::call".to_string()];
                if in_override {
                    overrides.extend([old.to_string(), old.to_string()]);
                } else {
                    baseline.extend([old.to_string(), old.to_string()]);
                }
                let request = inventory_request_term(&baseline, &overrides);
                let value = inventory
                    .clone()
                    .apply(&mut context, Value::data(request))
                    .unwrap();
                rejection(value, &context, "inventory", old, replacement);
            }
            for denied in [false, true] {
                let request = operation_request(old, denied);
                let value = operation
                    .clone()
                    .apply(&mut context, Value::data(request))
                    .unwrap();
                rejection(value, &context, "operation", old, replacement);
                let request = operation_request(replacement, denied);
                let hash = hash_term(&request);
                let value = operation
                    .clone()
                    .apply(&mut context, Value::data(request))
                    .unwrap();
                let term = plain_authority_result(value, &context, "operation").unwrap();
                let decoded = decode_result(term, replacement, hash, None).unwrap();
                assert_eq!(decoded.allowed, !denied, "{engine}: {replacement}");
                if denied {
                    assert_eq!(decoded.cap, Term::Nil);
                } else {
                    assert_eq!(
                        decoded.cap,
                        Term::Map(
                            [(TermOrdKey(Term::symbol(":op")), Term::symbol(replacement))].into()
                        )
                    );
                }
            }
            assert!(CapsPolicy::from_toml_str(&format!("allow = [\"{old}\"]")).is_err());
            assert!(CapsPolicy::from_toml_str(&format!("allow = [\"{replacement}\"]")).is_ok());
        }
        let custom = [
            "core/pkg::custom",
            "core/pkg::init-extra",
            "other/core/pkg::init",
        ];
        let mut names = RETIRED
            .iter()
            .map(|(_, new)| new.to_string())
            .collect::<Vec<_>>();
        names.extend(custom.map(str::to_string));
        let request = inventory_request_term(&names, &names);
        let hash = hash_term(&request);
        let value = inventory.apply(&mut context, Value::data(request)).unwrap();
        let term = plain_authority_result(value, &context, "inventory").unwrap();
        let domain = names.iter().cloned().collect::<BTreeSet<_>>();
        assert_eq!(
            decode_inventory_result(term, hash, &domain).unwrap(),
            domain.into_iter().collect::<Vec<_>>()
        );
        for op in custom {
            let request = operation_request(op, false);
            let hash = hash_term(&request);
            let value = operation
                .clone()
                .apply(&mut context, Value::data(request))
                .unwrap();
            let term = plain_authority_result(value, &context, "operation").unwrap();
            assert!(decode_result(term, op, hash, None).unwrap().allowed);
        }
    }
}
