fn write_pkg(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();

    let module = dir.join("mod.gc");
    fs::write(
        &module,
        r#"
          (def my/pkg::tests
            {
              "t1" { :body (fn (_) 1) :expect 1 }
            })
        "#,
    )
    .unwrap();

    let pkg = dir.join("package.toml");
    fs::write(
        &pkg,
        r#"
name = "patch-matrix"
version = "0.0.0"
modules = [{ path = "mod.gc", hash = "" }]
dependencies = []
obligations = ["core/obligation::unit-tests"]
tests = ["my/pkg::tests"]
"#,
    )
    .unwrap();
    pkg
}

fn write_patch(dir: &Path, term_src: &str) -> PathBuf {
    let p = dir.join("p.gcpatch");
    fs::write(&p, term_src).unwrap();
    p
}

fn write_refactor_pkg(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();

    let module = dir.join("mod.gc");
    fs::write(
        &module,
        r#"
          (def ::meta
            (quote
              {
                :module "pkg/refactor"
                :exports [pkg/refactor::public pkg/refactor::contract pkg/refactor::tests]
                :imports [pkg/dep::thing]
              }))
          (def pkg/refactor::public 1)
          (def pkg/refactor::internal 2)
          (def pkg/refactor::contract
            (fn (msg)
              (let ((x msg))
                x)))
          (def pkg/refactor::tests
            {
              "t1" { :body (fn (_) 1) :expect 1 }
            })
        "#,
    )
    .unwrap();

    let pkg = dir.join("package.toml");
    fs::write(
        &pkg,
        r#"
name = "patch-refactor"
version = "0.0.0"
modules = [{ path = "mod.gc", hash = "" }]
dependencies = []
obligations = ["core/obligation::unit-tests"]
tests = ["pkg/refactor::tests"]
"#,
    )
    .unwrap();
    pkg
}

fn patch_replace_form0(new_form_src: &str) -> String {
    // Replace the single top-level form ([:form 0]) with the provided CoreForm list.
    format!(
        r#"
          {{
            :version 1
            :intent "replace form"
            :provenance {{}}
            :ops [
              {{
                :op :replace-node
                :module-path "mod.gc"
                :path [[:form 0]]
                :new {new_form_src}
              }}
            ]
          }}
        "#
    )
}

fn semantic_node_index_for_mod(src: &str) -> Vec<gc_patches::SemanticNodeRecord> {
    gc_patches::semantic_node_index_for_module_with_frontend(
        "mod.gc",
        src,
        &gc_obligations::default_coreform_frontend(),
        StepLimit::Default,
        MemLimits::default(),
    )
    .unwrap()
}

fn copy_repo_toolchain_artifact(dir: &Path) -> PathBuf {
    let src = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../selfhost/toolchain.gc"
    ));
    let dst = dir.join("toolchain.gc");
    fs::copy(src, &dst).expect("copy selfhost toolchain artifact");
    dst
}

fn poison_artifact_binding(artifact: &Path, module_path: &str, binding_source: &str) {
    let source = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut root = parse_term(&source).expect("parse toolchain artifact");
    let Term::Map(root_map) = &mut root else {
        panic!("artifact root must be a map");
    };
    let Some(Term::Vector(modules)) = root_map.get_mut(&TermOrdKey(Term::symbol(":modules")))
    else {
        panic!("artifact :modules must be a vector");
    };
    let module = modules
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(map)
                if matches!(
                    map.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == module_path
                ) =>
            {
                Some(map)
            }
            _ => None,
        })
        .expect("artifact module");
    let source = match module.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(source)) => source.clone(),
        _ => panic!("artifact module source"),
    };
    let poisoned = format!("{source}\n{binding_source}\n");
    let forms = canonicalize_module(parse_module(&poisoned).expect("parse poisoned module"))
        .expect("canonicalize poisoned module");
    module.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned));
    module.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(forms.clone()),
    );
    module.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(hash_module(&forms).to_vec().into()),
    );
    fs::write(artifact, print_term(&root)).expect("write poisoned artifact");
}

fn poison_patch_schema_validate_patch_unknown_op(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let modules = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules");
    let Term::Vector(entries) = modules else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(mm)
                if matches!(
                    mm.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == "selfhost/patch_schema_apply_v1.gc"
                ) =>
            {
                Some(mm)
            }
            _ => None,
        })
        .expect("selfhost/patch_schema_apply_v1.gc entry");

    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch schema apply module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::validate-patch (fn (t) ((core/error::make2 \"core/patch-schema\") \"unknown :op\")))\n"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    let poisoned_hash = hash_module(&poisoned_forms);
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(poisoned_hash.to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_authority_node_index(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let Term::Vector(entries) = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules")
    else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(module)
                if matches!(
                    module.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == "selfhost/patch_authority_identity_v1.gc"
                ) =>
            {
                Some(module)
            }
            _ => None,
        })
        .expect("patch authority module");
    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch authority module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::patch-semantic-node-index (fn (request) {{:kind \"genesis/patch-node-index-v0.1\" :module-h \"{}\" :module-path \"mod.gc\" :nodes [] :ok true :profile \"genesis/patch-authority-v0.1\" :v 1}}))\n",
        "0".repeat(64)
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms.clone()),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(hash_module(&poisoned_forms).to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_authority_normalize(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let Term::Vector(entries) = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules")
    else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(module)
                if matches!(
                    module.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path))
                        if path == "selfhost/patch_authority_normalize_v1.gc"
                ) =>
            {
                Some(module)
            }
            _ => None,
        })
        .expect("patch normalization authority module");
    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch normalization authority module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::patch-normalize (fn (request) {{:kind \"genesis/patch-normalize-v0.1\" :normalized-patch {{:intent \"poisoned\" :ops [] :provenance {{}} :version 1}} :ok true :op-identities [] :patch-h \"{zeros}\" :profile \"genesis/patch-authority-v0.1\" :source-patch-h \"{zeros}\" :v 1}}))\n",
        zeros = "0".repeat(64)
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms.clone()),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(hash_module(&poisoned_forms).to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_authority_preflight(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let Term::Vector(entries) = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules")
    else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(module)
                if matches!(
                    module.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path))
                        if path == "selfhost/patch_authority_preflight_v1.gc"
                ) =>
            {
                Some(module)
            }
            _ => None,
        })
        .expect("patch preflight authority module");
    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch preflight authority module missing :source"),
    };
    let poisoned_src = format!(
        r#"{module_src}
(def core/cli::patch-preflight
  (fn (request)
    {{:checks []
      :conflict nil
      :final-path-states ((core/map::get request) (quote :path-states))
      :kind "genesis/patch-preflight-v0.1"
      :ok true
      :patch-h (selfhost/hash::hash-term ((core/map::get request) (quote :patch)))
      :path-states-h (selfhost/hash::hash-term ((core/map::get request) (quote :path-states)))
      :profile "genesis/patch-authority-v0.1"
      :v 1}}))
"#
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms.clone()),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(hash_module(&poisoned_forms).to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_authority_preflight_final_state(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let Term::Vector(entries) = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules")
    else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(module)
                if matches!(
                    module.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path))
                        if path == "selfhost/patch_authority_preflight_v1.gc"
                ) =>
            {
                Some(module)
            }
            _ => None,
        })
        .expect("patch preflight authority module");
    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch preflight authority module missing :source"),
    };
    let poisoned_src = module_src.replacen(
        "(((core/map::put result) (quote :state))\n            (((core/map::put ((core/map::get result) (quote :state))) path) next-state))",
        "(((core/map::put result) (quote :state))\n            (((core/map::put ((core/map::get result) (quote :state))) path) \"other\"))",
        1,
    );
    assert_ne!(
        poisoned_src, module_src,
        "preflight transition poison applied"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms.clone()),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(hash_module(&poisoned_forms).to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_refactor_rename_symbol_forms(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let modules = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules");
    let Term::Vector(entries) = modules else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(mm)
                if matches!(
                    mm.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == "selfhost/patch_schema_refactor_v1.gc"
                ) =>
            {
                Some(mm)
            }
            _ => None,
        })
        .expect("selfhost/patch_schema_refactor_v1.gc entry");

    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch refactor module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::rename-symbol-forms (fn (req) ((core/error::make2 \"core/patch-schema\") \"rename-symbol poisoned\")))\n"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    let poisoned_hash = hash_module(&poisoned_forms);
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(poisoned_hash.to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_refactor_split_module_forms(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let modules = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules");
    let Term::Vector(entries) = modules else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(mm)
                if matches!(
                    mm.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == "selfhost/patch_schema_refactor_v1.gc"
                ) =>
            {
                Some(mm)
            }
            _ => None,
        })
        .expect("selfhost/patch_schema_refactor_v1.gc entry");

    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch refactor module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::split-module-forms (fn (req) ((core/error::make2 \"core/patch-schema\") \"split-module poisoned\")))\n"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    let poisoned_hash = hash_module(&poisoned_forms);
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(poisoned_hash.to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_refactor_rewrite_meta_list_forms(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let modules = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules");
    let Term::Vector(entries) = modules else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(mm)
                if matches!(
                    mm.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path))
                        if path == "selfhost/patch_schema_refactor_meta_migrate_v1.gc"
                ) =>
            {
                Some(mm)
            }
            _ => None,
        })
        .expect("selfhost/patch_schema_refactor_meta_migrate_v1.gc entry");

    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch refactor module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::rewrite-meta-list-forms (fn (req) ((core/error::make2 \"core/patch-schema\") \"rewrite-meta-list poisoned\")))\n"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    let poisoned_hash = hash_module(&poisoned_forms);
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(poisoned_hash.to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}

fn poison_patch_manifest_move_module(artifact: &Path) {
    let src = fs::read_to_string(artifact).expect("read toolchain artifact");
    let mut term = parse_term(&src).expect("parse toolchain artifact");
    let Term::Map(root) = &mut term else {
        panic!("artifact root must be map");
    };
    let modules = root
        .get_mut(&TermOrdKey(Term::symbol(":modules")))
        .expect("artifact :modules");
    let Term::Vector(entries) = modules else {
        panic!("artifact :modules must be vector");
    };
    let patch_mod = entries
        .iter_mut()
        .find_map(|entry| match entry {
            Term::Map(mm)
                if matches!(
                    mm.get(&TermOrdKey(Term::symbol(":path"))),
                    Some(Term::Str(path)) if path == "selfhost/patch_schema_manifest_v1.gc"
                ) =>
            {
                Some(mm)
            }
            _ => None,
        })
        .expect("selfhost/patch_schema_manifest_v1.gc entry");

    let module_src = match patch_mod.get(&TermOrdKey(Term::symbol(":source"))) {
        Some(Term::Str(src)) => src.clone(),
        _ => panic!("patch manifest module missing :source"),
    };
    let poisoned_src = format!(
        "{module_src}\n(def core/cli::manifest-apply-move-module (fn (manifest) (fn (from) (fn (to) ((core/error::make2 \"core/patch-schema\") \"move-module poisoned\")))))\n"
    );
    let poisoned_forms = canonicalize_module(parse_module(&poisoned_src).expect("parse poisoned"))
        .expect("canonicalize poisoned");
    let poisoned_hash = hash_module(&poisoned_forms);
    patch_mod.insert(TermOrdKey(Term::symbol(":source")), Term::Str(poisoned_src));
    patch_mod.insert(
        TermOrdKey(Term::symbol(":forms")),
        Term::Vector(poisoned_forms),
    );
    patch_mod.insert(
        TermOrdKey(Term::symbol(":module-h")),
        Term::Bytes(poisoned_hash.to_vec().into()),
    );
    fs::write(artifact, print_term(&term)).expect("write poisoned artifact");
}
