use super::*;

#[test]
fn pkg_snapshot_authority_constructs_exact_objects_and_is_required_before_storage() {
    let td = tempfile::tempdir().unwrap();
    let workspace_dir = td.path().join("workspace");
    let store_dir = td.path().join("store");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    std::fs::write(
        workspace_dir.join("package.toml"),
        r#"
name = "demo"
version = "0.1.0"
dependencies = []
obligations = ["core/obligation::unit-tests"]

[[modules]]
path = "demo.gc"
"#,
    )
    .unwrap();
    let source = "(def demo::x 1)\n";
    std::fs::write(workspace_dir.join("demo.gc"), source).unwrap();

    let payload = parse_term(r#"{:pkg "package.toml"}"#).unwrap();
    let (forms, hash) = mk_prog("core/pkg-low::snapshot", &payload);
    let mut context = EvalCtx::new();
    let prelude = build_prelude(&mut context);
    let mut environment = prelude.env;
    let program = eval_module(&mut context, &mut environment, &forms).unwrap();
    let caps = mk_caps_for_pkg_snapshot(&workspace_dir, &store_dir);
    let result = run(
        &mut context,
        &caps,
        program,
        hash,
        "gc_effects-test".to_string(),
    )
    .unwrap();
    let Term::Map(output) = result.value.to_term_for_log(None) else {
        panic!("snapshot result must be a map");
    };
    let Some(Term::Str(snapshot_hash)) = output.get(&TermOrdKey(Term::symbol(":snapshot"))) else {
        panic!("snapshot result must contain a string :snapshot");
    };
    let store = gc_effects::ArtifactStore::open(&store_dir).unwrap();
    let snapshot =
        parse_term(std::str::from_utf8(&store.get_bytes(snapshot_hash).unwrap()).unwrap()).unwrap();
    let Term::Map(snapshot) = snapshot else {
        panic!("stored snapshot must be a map");
    };
    assert_eq!(
        snapshot.get(&TermOrdKey(Term::symbol(":pkg/name"))),
        Some(&Term::Str("demo".to_string()))
    );
    let Some(Term::Vector(modules)) = snapshot.get(&TermOrdKey(Term::symbol(":modules"))) else {
        panic!("stored snapshot must contain a module vector");
    };
    let canonical =
        gc_coreform::canonicalize_module(gc_coreform::parse_module(source).unwrap()).unwrap();
    let Term::Map(module) = &modules[0] else {
        panic!("stored snapshot module must be a map");
    };
    assert_eq!(
        module.get(&TermOrdKey(Term::symbol(":module-h"))),
        Some(&Term::Bytes(
            gc_coreform::hash_module(&canonical).to_vec().into()
        ))
    );

    let missing_store = td.path().join("missing-store");
    let missing_caps =
        CapsPolicy::from_toml_str(&pkg_snapshot_caps_source(&workspace_dir, &missing_store))
            .unwrap();
    let (missing_forms, missing_hash) = mk_prog("core/pkg-low::snapshot", &payload);
    let mut missing_context = EvalCtx::new();
    let missing_prelude = build_prelude(&mut missing_context);
    let mut missing_environment = missing_prelude.env;
    let missing_program = eval_module(
        &mut missing_context,
        &mut missing_environment,
        &missing_forms,
    )
    .unwrap();
    let error = match run(
        &mut missing_context,
        &missing_caps,
        missing_program,
        missing_hash,
        "gc_effects-test".to_string(),
    ) {
        Ok(_) => panic!("snapshot must fail closed without selfhost authority"),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(
        message.contains(
            "package-manifest consumers require the artifact-loaded GenesisCode authority"
        ),
        "unexpected missing-authority error: {message}"
    );
    assert_eq!(std::fs::read_dir(&missing_store).unwrap().count(), 0);
}

#[test]
fn sync_push_then_pull_transfers_full_closure_and_updates_refs() {
    let reg = Arc::new(MemRegistry::new());
    gc_registry::register_inproc("t1", reg.clone()).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t1");

    // Policy artifact is remote-known (preloaded).
    let policy_t = mk_policy_artifact();
    let policy_hex = reg.put_artifact(print_term(&policy_t).as_bytes());

    // Local workspace dirs.
    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);

    let local_store = gc_effects::ArtifactStore::open(&store_dir).unwrap();
    let local_policy_hex = local_store
        .put_bytes(print_term(&policy_t).as_bytes())
        .unwrap();
    assert_eq!(local_policy_hex, policy_hex);

    let module_art = parse_term(r#"{:kind "module" :v 1 :content "ok"}"#).unwrap();
    let module_hex = local_store
        .put_bytes(print_term(&module_art).as_bytes())
        .unwrap();
    let module_h = gc_coreform::hash_term(&module_art);

    let extra_patch_val = parse_term(r#"{:kind "extra" :v 1 :note "patch-ref"}"#).unwrap();
    let extra_patch_hex = local_store
        .put_bytes(print_term(&extra_patch_val).as_bytes())
        .unwrap();

    let extra_data_val = parse_term(r#"{:kind "extra" :v 1 :note "evidence-data"}"#).unwrap();
    let extra_data_hex = local_store
        .put_bytes(print_term(&extra_data_val).as_bytes())
        .unwrap();

    let patch_t = mk_patch_with_value(&extra_patch_hex);
    let patch_hex = local_store
        .put_bytes(print_term(&patch_t).as_bytes())
        .unwrap();

    let evidence_t = mk_evidence_with_data(&extra_data_hex);
    let evidence_hex = local_store
        .put_bytes(print_term(&evidence_t).as_bytes())
        .unwrap();

    let snap_t = mk_snapshot(&module_hex, module_h);
    let snap_hex = local_store
        .put_bytes(print_term(&snap_t).as_bytes())
        .unwrap();

    let commit_t = mk_commit(&snap_hex, &patch_hex, &evidence_hex);
    let commit_hex = local_store
        .put_bytes(print_term(&commit_t).as_bytes())
        .unwrap();

    let push_payload = parse_term(&format!(
        r#"{{
          :remote "{remote}"
          :roots ["{commit_hex}"]
          :depth 0
          :set-refs [
            {{ :name "refs/heads/main" :hash "{commit_hex}" :policy "{policy_hex}" :expected-old nil }}
          ]
        }}"#
    ))
    .unwrap();
    let (push_forms, push_h) = mk_prog("core/sync::push", &push_payload);
    let mut ctx = EvalCtx::new();
    let prelude = build_prelude(&mut ctx);
    let mut env = prelude.env;
    let prog = eval_module(&mut ctx, &mut env, &push_forms).unwrap();
    let r = run(&mut ctx, &caps, prog, push_h, "gc_effects-test".to_string()).unwrap();
    assert!(
        !matches!(r.value, Value::Sealed { .. }),
        "push returned error: {}",
        r.value.debug_repr()
    );

    assert_eq!(reg.ref_get("refs/heads/main"), Some(commit_hex.clone()));
    for h in [
        &commit_hex,
        &snap_hex,
        &module_hex,
        &patch_hex,
        &evidence_hex,
        &extra_patch_hex,
        &extra_data_hex,
    ] {
        assert!(reg.has(h), "missing remote artifact {h}");
    }

    // Pull into a fresh local store/refs.
    let td2 = tempfile::tempdir().unwrap();
    let store_dir2 = td2.path().join("store");
    let refs_path2 = td2.path().join("refs.gc");
    let caps2 = mk_caps_for_sync(&store_dir2, &refs_path2, &remote_allow);

    let pull_payload = parse_term(&format!(
        r#"{{
          :remote "{remote}"
          :refs ["refs/heads/main"]
          :depth 0
          :force true
        }}"#
    ))
    .unwrap();
    let (pull_forms, pull_h) = mk_prog("core/sync::pull", &pull_payload);
    let mut ctx2 = EvalCtx::new();
    let prelude2 = build_prelude(&mut ctx2);
    let mut env2 = prelude2.env;
    let prog2 = eval_module(&mut ctx2, &mut env2, &pull_forms).unwrap();
    let r2 = run(
        &mut ctx2,
        &caps2,
        prog2,
        pull_h,
        "gc_effects-test".to_string(),
    )
    .unwrap();
    assert!(
        !matches!(r2.value, Value::Sealed { .. }),
        "pull returned error: {}",
        r2.value.debug_repr()
    );

    let store2 = gc_effects::ArtifactStore::open(&store_dir2).unwrap();
    for h in [
        &commit_hex,
        &snap_hex,
        &module_hex,
        &patch_hex,
        &evidence_hex,
        &extra_patch_hex,
        &extra_data_hex,
    ] {
        assert!(store2.path_for(h).exists(), "missing pulled artifact {h}");
        store2.verify_hex(h).unwrap();
    }
    let refs2 = gc_effects::RefsDb::open(&refs_path2).unwrap();
    assert_eq!(
        refs2.get("refs/heads/main").unwrap(),
        Some(commit_hex.clone())
    );

    // Replay the pull run for determinism.
    let log_term = r2.log.to_term();
    let log2 = EffectLog::from_term(&log_term).unwrap();
    let mut ctx3 = EvalCtx::new();
    let prelude3 = build_prelude(&mut ctx3);
    let mut env3 = prelude3.env;
    let prog3 = eval_module(&mut ctx3, &mut env3, &pull_forms).unwrap();
    let v3 = replay(&mut ctx3, prog3, &log2).unwrap();
    assert_eq!(value_hash(&r2.value), value_hash(&v3));
}

#[test]
fn sync_push_rejects_open_typed_commit_before_remote_upload() {
    let reg = Arc::new(MemRegistry::new());
    gc_registry::register_inproc("t_sync_push_open_commit", reg.clone()).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t_sync_push_open_commit");

    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);
    let store = gc_effects::ArtifactStore::open(&store_dir).unwrap();
    let patch = parse_term(r#"{:type :vcs/patch :v 1 :ops []}"#).unwrap();
    let patch_hash = store.put_bytes(print_term(&patch).as_bytes()).unwrap();
    let snapshot = parse_term(
        r#"{:type :vcs/snapshot :v 1 :kind :module :module/name "open" :defs {} :exports [] :obligations []}"#,
    )
    .unwrap();
    let snapshot_hash = store.put_bytes(print_term(&snapshot).as_bytes()).unwrap();
    let open_commit = mk_open_commit(&snapshot_hash, &patch_hash);
    let commit_hash = store
        .put_bytes(print_term(&open_commit).as_bytes())
        .unwrap();

    let payload = parse_term(&format!(
        r#"{{:remote "{remote}" :roots ["{commit_hash}"] :depth 0}}"#
    ))
    .unwrap();
    let (forms, hash) = mk_prog("core/sync::push", &payload);
    let mut context = EvalCtx::new();
    let prelude = build_prelude(&mut context);
    let mut environment = prelude.env;
    let program = eval_module(&mut context, &mut environment, &forms).unwrap();
    let result = run(
        &mut context,
        &caps,
        program,
        hash,
        "gc_effects-test".to_string(),
    )
    .unwrap();

    assert!(is_sealed_error(
        &context,
        &result.value,
        "core/sync/bad-commit"
    ));
    assert!(!reg.has(&commit_hash));
    assert!(!reg.has(&patch_hash));
    assert!(!reg.has(&snapshot_hash));
}

#[test]
fn sync_pull_rejects_open_typed_commit_before_local_ref_update() {
    let reg = Arc::new(MemRegistry::new());
    gc_registry::register_inproc("t_sync_pull_open_commit", reg.clone()).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t_sync_pull_open_commit");
    let patch = parse_term(r#"{:type :vcs/patch :v 1 :ops []}"#).unwrap();
    let patch_hash = reg.put_artifact(print_term(&patch).as_bytes());
    let snapshot = parse_term(
        r#"{:type :vcs/snapshot :v 1 :kind :module :module/name "open" :defs {} :exports [] :obligations []}"#,
    )
    .unwrap();
    let snapshot_hash = reg.put_artifact(print_term(&snapshot).as_bytes());
    let open_commit = mk_open_commit(&snapshot_hash, &patch_hash);
    let commit_hash = reg.put_artifact(print_term(&open_commit).as_bytes());
    reg.st
        .lock()
        .expect("registry state")
        .refs
        .insert("refs/heads/open".to_string(), commit_hash);

    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);
    let payload = parse_term(&format!(
        r#"{{:remote "{remote}" :refs ["refs/heads/open"] :depth 0 :force true}}"#
    ))
    .unwrap();
    let (forms, hash) = mk_prog("core/sync::pull", &payload);
    let mut context = EvalCtx::new();
    let prelude = build_prelude(&mut context);
    let mut environment = prelude.env;
    let program = eval_module(&mut context, &mut environment, &forms).unwrap();
    let result = run(
        &mut context,
        &caps,
        program,
        hash,
        "gc_effects-test".to_string(),
    )
    .unwrap();

    assert!(is_sealed_error(
        &context,
        &result.value,
        "core/sync/bad-commit"
    ));
    let refs = gc_effects::RefsDb::open(&refs_path).unwrap();
    assert_eq!(refs.get("refs/heads/open").unwrap(), None);
}

#[test]
fn sync_push_uses_chunked_upload_when_remote_advertises_small_chunks() {
    let reg = Arc::new(MemRegistry::new_with_max_chunk_bytes(32));
    gc_registry::register_inproc("t_sync_chunked", reg.clone()).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t_sync_chunked");

    let policy_t = mk_policy_artifact();
    let policy_hex = reg.put_artifact(print_term(&policy_t).as_bytes());

    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);

    let local_store = gc_effects::ArtifactStore::open(&store_dir).unwrap();
    let local_policy_hex = local_store
        .put_bytes(print_term(&policy_t).as_bytes())
        .unwrap();
    assert_eq!(local_policy_hex, policy_hex);

    let module_art = parse_term(r#"{:kind "module" :v 1 :content "ok"}"#).unwrap();
    let module_hex = local_store
        .put_bytes(print_term(&module_art).as_bytes())
        .unwrap();
    let module_h = gc_coreform::hash_term(&module_art);
    let patch_t = mk_patch_with_value(&module_hex);
    let patch_hex = local_store
        .put_bytes(print_term(&patch_t).as_bytes())
        .unwrap();
    let evidence_t = mk_evidence_with_data(&module_hex);
    let evidence_hex = local_store
        .put_bytes(print_term(&evidence_t).as_bytes())
        .unwrap();
    let snap_t = mk_snapshot(&module_hex, module_h);
    let snap_hex = local_store
        .put_bytes(print_term(&snap_t).as_bytes())
        .unwrap();
    let commit_t = mk_commit(&snap_hex, &patch_hex, &evidence_hex);
    let commit_hex = local_store
        .put_bytes(print_term(&commit_t).as_bytes())
        .unwrap();

    let push_payload = parse_term(&format!(
        r#"{{
          :remote "{remote}"
          :roots ["{commit_hex}"]
          :depth 0
          :set-refs [
            {{ :name "refs/heads/main" :hash "{commit_hex}" :policy "{policy_hex}" :expected-old nil }}
          ]
        }}"#
    ))
    .unwrap();
    let (push_forms, push_h) = mk_prog("core/sync::push", &push_payload);
    let mut ctx = EvalCtx::new();
    let prelude = build_prelude(&mut ctx);
    let mut env = prelude.env;
    let prog = eval_module(&mut ctx, &mut env, &push_forms).unwrap();
    let r = run(&mut ctx, &caps, prog, push_h, "gc_effects-test".to_string()).unwrap();
    assert!(
        !matches!(r.value, Value::Sealed { .. }),
        "push returned error: {}",
        r.value.debug_repr()
    );
    assert_eq!(reg.ref_get("refs/heads/main"), Some(commit_hex));

    let (starts, chunks, finishes) = reg.upload_counts();
    assert!(starts > 0, "expected chunked upload start calls");
    assert!(chunks >= starts, "expected chunk upload calls");
    assert!(finishes > 0, "expected chunked upload finish calls");
}

#[test]
fn sync_push_rejects_duplicate_set_ref_targets_in_payload() {
    let reg = Arc::new(MemRegistry::new());
    gc_registry::register_inproc("t_sync_dup_set_ref", reg).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t_sync_dup_set_ref");

    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);

    let commit_hex = "a".repeat(64);
    let policy_hex = "b".repeat(64);
    let payload = parse_term(&format!(
        r#"{{
          :remote "{remote}"
          :roots ["{commit_hex}"]
          :depth 0
          :set-refs [
            {{ :name "refs/heads/main" :hash "{commit_hex}" :policy "{policy_hex}" }}
            {{ :name "refs/heads/main" :hash "{commit_hex}" :policy "{policy_hex}" }}
          ]
        }}"#
    ))
    .unwrap();
    let (forms, h) = mk_prog("core/sync::push", &payload);
    let mut ctx = EvalCtx::new();
    let prelude = build_prelude(&mut ctx);
    let mut env = prelude.env;
    let prog = eval_module(&mut ctx, &mut env, &forms).unwrap();
    let r = run(&mut ctx, &caps, prog, h, "gc_effects-test".to_string()).unwrap();
    assert!(is_sealed_error(&ctx, &r.value, "core/sync/bad-payload"));
}

#[test]
fn sync_push_set_refs_preflight_fails_before_upload() {
    let reg = Arc::new(MemRegistry::new());
    gc_registry::register_inproc("t_sync_preflight", reg.clone()).expect("register inproc");
    let (remote, remote_allow) = mk_remote("t_sync_preflight");

    let td = tempfile::tempdir().unwrap();
    let store_dir = td.path().join("store");
    let refs_path = td.path().join("refs.gc");
    let caps = mk_caps_for_sync(&store_dir, &refs_path, &remote_allow);
    let local_store = gc_effects::ArtifactStore::open(&store_dir).unwrap();

    let module_art = parse_term(r#"{:kind "module" :v 1 :content "ok"}"#).unwrap();
    let module_hex = local_store
        .put_bytes(print_term(&module_art).as_bytes())
        .unwrap();
    let module_h = gc_coreform::hash_term(&module_art);
    let snap_t = mk_snapshot(&module_hex, module_h);
    let snap_hex = local_store
        .put_bytes(print_term(&snap_t).as_bytes())
        .unwrap();
    let patch_t = parse_term(r#"{:type :vcs/patch :v 1 :ops []}"#).unwrap();
    let patch_hex = local_store
        .put_bytes(print_term(&patch_t).as_bytes())
        .unwrap();
    let commit_bad_t = parse_term(&format!(
        r#"{{
          :type :vcs/commit
          :v 1
          :parents []
          :target {{ :kind :package :name "my-lib" }}
          :base nil
          :patch "{patch_hex}"
          :result "{snap_hex}"
          :obligations []
          :evidence []
          :attestations []
          :message "missing obligation"
        }}"#
    ))
    .unwrap();
    let commit_bad_hex = local_store
        .put_bytes(print_term(&commit_bad_t).as_bytes())
        .unwrap();

    let policy_t = mk_policy_artifact();
    let policy_hex = local_store
        .put_bytes(print_term(&policy_t).as_bytes())
        .unwrap();

    let payload = parse_term(&format!(
        r#"{{
          :remote "{remote}"
          :roots ["{commit_bad_hex}"]
          :depth 0
          :set-refs [
            {{ :name "refs/heads/main" :hash "{commit_bad_hex}" :policy "{policy_hex}" }}
          ]
        }}"#
    ))
    .unwrap();
    let (forms, h) = mk_prog("core/sync::push", &payload);
    let mut ctx = EvalCtx::new();
    let prelude = build_prelude(&mut ctx);
    let mut env = prelude.env;
    let prog = eval_module(&mut ctx, &mut env, &forms).unwrap();
    let r = run(&mut ctx, &caps, prog, h, "gc_effects-test".to_string()).unwrap();
    assert!(is_sealed_error(
        &ctx,
        &r.value,
        "core/refs/missing-obligation"
    ));
    assert!(!reg.has(&commit_bad_hex));
    assert_eq!(reg.ref_get("refs/heads/main"), None);
}

// Keep these cases in this integration crate so test names and filters stay stable.
include!("publication_and_package_bridge.rs");
