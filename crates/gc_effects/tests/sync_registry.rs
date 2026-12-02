use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use gc_coreform::{Term, TermOrdKey, parse_term, print_term};
use gc_kernel::{EvalCtx, Value, eval_module, value_hash};
use gc_prelude::{SelfhostBootstrapMode, build_prelude};

use gc_effects::{CapsPolicy, Decision, EffectLog, run};
#[path = "support/replay.rs"]
mod replay_support;
use replay_support::replay;

include!("sync_registry/registry_fixture.rs");

fn selfhost_sync_caps(source: &str) -> CapsPolicy {
    let artifact = std::env::var_os("GENESIS_SELFHOST_TOOLCHAIN_ARTIFACT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../selfhost/toolchain.gc")
        })
        .canonicalize()
        .expect("canonical selfhost artifact path");
    CapsPolicy::from_toml_str_with_selfhost_authority(
        source,
        SelfhostBootstrapMode::ArtifactOnly,
        Some(&artifact),
    )
    .expect("selfhost-authorized sync caps")
}

fn mk_caps_for_sync(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
) -> CapsPolicy {
    mk_caps_for_sync_with_limits_and_auth(
        store_dir,
        refs_path,
        remote_allow,
        None,
        None,
        None,
        None,
    )
}

fn mk_caps_for_sync_with_auth_token(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
    auth_token: &str,
) -> CapsPolicy {
    mk_caps_for_sync_with_limits_and_auth(
        store_dir,
        refs_path,
        remote_allow,
        None,
        None,
        Some(auth_token),
        None,
    )
}

fn mk_caps_for_sync_with_basic_auth(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
    basic_username: &str,
    basic_password: &str,
) -> CapsPolicy {
    let s = format!(
        r#"
allow = ["core/sync::push", "core/sync::pull"]

[store]
dir = "{store_dir}"

[refs]
path = "{refs_path}"

[op."core/sync::push"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
basic_username = "{basic_username}"
basic_password = "{basic_password}"

[op."core/sync::pull"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
basic_username = "{basic_username}"
basic_password = "{basic_password}"
"#,
        store_dir = store_dir.display(),
        refs_path = refs_path.display(),
        remote_allow = remote_allow,
        basic_username = basic_username,
        basic_password = basic_password
    );
    selfhost_sync_caps(&s)
}

fn mk_caps_for_sync_with_mtls_files(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
    ca_pem_path: &std::path::Path,
    identity_pem_path: &std::path::Path,
) -> CapsPolicy {
    let s = format!(
        r#"
allow = ["core/sync::push", "core/sync::pull"]

[store]
dir = "{store_dir}"

[refs]
path = "{refs_path}"

[op."core/sync::push"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
mtls_ca_pem = "{ca_pem_path}"
mtls_identity_pem = "{identity_pem_path}"

[op."core/sync::pull"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
mtls_ca_pem = "{ca_pem_path}"
mtls_identity_pem = "{identity_pem_path}"
"#,
        store_dir = store_dir.display(),
        refs_path = refs_path.display(),
        remote_allow = remote_allow,
        ca_pem_path = ca_pem_path.display(),
        identity_pem_path = identity_pem_path.display(),
    );
    selfhost_sync_caps(&s)
}

fn mk_caps_for_sync_with_limits(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
    max_artifact_bytes: Option<usize>,
    max_batch_bytes: Option<usize>,
) -> CapsPolicy {
    mk_caps_for_sync_with_limits_and_auth(
        store_dir,
        refs_path,
        remote_allow,
        max_artifact_bytes,
        max_batch_bytes,
        None,
        None,
    )
}

fn mk_caps_for_sync_with_limits_and_auth(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
    max_artifact_bytes: Option<usize>,
    max_batch_bytes: Option<usize>,
    auth_token: Option<&str>,
    auth_token_env: Option<&str>,
) -> CapsPolicy {
    let pull_limits = {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = max_artifact_bytes {
            parts.push(format!("max_artifact_bytes = {v}"));
        }
        if let Some(v) = max_batch_bytes {
            parts.push(format!("max_batch_bytes = {v}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("\n{}\n", parts.join("\n"))
        }
    };
    let auth_pull = match (auth_token, auth_token_env) {
        (Some(token), None) => format!("\nauth_token = \"{token}\""),
        (None, Some(env)) => format!("\nauth_token_env = \"{env}\""),
        _ => String::new(),
    };
    let auth_push = auth_pull.clone();
    let s = format!(
        r#"
allow = ["core/sync::push", "core/sync::pull"]

[store]
dir = "{store_dir}"

[refs]
path = "{refs_path}"

[op."core/sync::push"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
{auth_push}

[op."core/sync::pull"]
remote_allow = ["{remote_allow}"]
transfer_workers = 4
{auth_pull}
{pull_limits}
"#,
        store_dir = store_dir.display(),
        refs_path = refs_path.display(),
        remote_allow = remote_allow,
        pull_limits = pull_limits,
        auth_pull = auth_pull,
        auth_push = auth_push
    );
    selfhost_sync_caps(&s)
}

fn mk_caps_for_pkg_publish(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
) -> CapsPolicy {
    let artifact = std::env::var_os("GENESIS_SELFHOST_TOOLCHAIN_ARTIFACT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../selfhost/toolchain.gc")
        })
        .canonicalize()
        .expect("canonical selfhost artifact path");
    CapsPolicy::from_toml_str_with_selfhost_authority(
        &pkg_publish_caps_source(store_dir, refs_path, remote_allow),
        SelfhostBootstrapMode::ArtifactOnly,
        Some(&artifact),
    )
    .expect("selfhost-authorized publish caps")
}

fn pkg_publish_caps_source(
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    remote_allow: &str,
) -> String {
    format!(
        r#"
allow = ["core/pkg-low::publish"]

[store]
dir = "{store_dir}"

[refs]
path = "{refs_path}"

[op."core/pkg-low::publish"]
remote_allow = ["{remote_allow}"]
"#,
        store_dir = store_dir.display(),
        refs_path = refs_path.display(),
        remote_allow = remote_allow
    )
}

fn pkg_snapshot_caps_source(
    workspace_dir: &std::path::Path,
    store_dir: &std::path::Path,
) -> String {
    format!(
        r#"
allow = ["core/pkg-low::snapshot"]

[store]
dir = "{store_dir}"

[op."core/pkg-low::snapshot"]
base_dir = "{workspace_dir}"
"#,
        workspace_dir = workspace_dir.display(),
        store_dir = store_dir.display(),
    )
}

fn mk_caps_for_pkg_snapshot(
    workspace_dir: &std::path::Path,
    store_dir: &std::path::Path,
) -> CapsPolicy {
    let artifact = std::env::var_os("GENESIS_SELFHOST_TOOLCHAIN_ARTIFACT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../selfhost/toolchain.gc")
        })
        .canonicalize()
        .expect("canonical selfhost artifact path");
    CapsPolicy::from_toml_str_with_selfhost_authority(
        &pkg_snapshot_caps_source(workspace_dir, store_dir),
        SelfhostBootstrapMode::ArtifactOnly,
        Some(&artifact),
    )
    .expect("selfhost-authorized snapshot caps")
}

fn mk_caps_for_pkg_bridge(
    base_dir: &std::path::Path,
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
) -> (CapsPolicy, String) {
    let (public_key, signature) = pkg_bridge_test_signature();
    let s = pkg_bridge_caps_source(base_dir, store_dir, refs_path, &signature);
    let artifact = std::env::var_os("GENESIS_SELFHOST_TOOLCHAIN_ARTIFACT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../selfhost/toolchain.gc")
        })
        .canonicalize()
        .expect("canonical selfhost artifact path");
    let caps = CapsPolicy::from_toml_str_with_selfhost_authority(
        &s,
        SelfhostBootstrapMode::ArtifactOnly,
        Some(&artifact),
    )
    .expect("selfhost-authorized caps");
    (caps, public_key)
}

fn mk_caps_for_pkg_bridge_without_selfhost(
    base_dir: &std::path::Path,
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
) -> CapsPolicy {
    CapsPolicy::from_toml_str(&pkg_bridge_caps_source(
        base_dir, store_dir, refs_path, &[0; 64],
    ))
    .expect("caps")
}

fn pkg_bridge_caps_source(
    base_dir: &std::path::Path,
    store_dir: &std::path::Path,
    refs_path: &std::path::Path,
    signature: &[u8; 64],
) -> String {
    let response = print_term(&Term::Map(
        [
            (TermOrdKey(Term::symbol(":ok")), Term::Bool(true)),
            (
                TermOrdKey(Term::symbol(":signature")),
                Term::Bytes(signature.to_vec().into()),
            ),
        ]
        .into_iter()
        .collect(),
    ));
    format!(
        r#"
allow = ["core/pkg-low::bridge", "core/crypto::sign"]

[store]
dir = "{store_dir}"

[refs]
path = "{refs_path}"

[op."core/pkg-low::bridge"]
base_dir = "{base_dir}"

[op."core/crypto::sign"]
allow_algorithms = ["ed25519"]
allow_key_ids = ["mirror-key"]
max_message_bytes = 4096
max_context_bytes = 256
wasi_bridge_profile = true
wasi_bridge_response = {response:?}
"#,
        base_dir = base_dir.display(),
        store_dir = store_dir.display(),
        refs_path = refs_path.display(),
    )
}

fn pkg_bridge_test_signature() -> (String, [u8; 64]) {
    let source_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let provenance = parse_term(&format!(
        r#"{{:type :gcpm/external-provenance :v 1 :ecosystem "crates" :name "serde" :version "1.0.217" :source "serde@1.0.217" :source-hash "{source_hash}"}}"#
    ))
    .unwrap();
    let provenance_h = bridge_object_hash(&provenance);
    let conversion_data = parse_term(&format!(
        r#"{{:type :gcpm/bridge-conversion :v 1 :toolchain "genesis/pkg-low::bridge-v0.1" :ecosystem "crates" :name "serde" :version "1.0.217" :source "serde@1.0.217" :source-hash "{source_hash}" :provenance-root "{provenance_h}" :replay {{:algorithm "identity-source-hash" :input-hash "{source_hash}"}}}}"#
    ))
    .unwrap();
    let conversion_data_h = bridge_object_hash(&conversion_data);
    let evidence = parse_term(&format!(
        r#"{{:type :vcs/evidence :v 1 :kind :equivalence :inputs ["{provenance_h}"] :outputs [] :data "{conversion_data_h}"}}"#
    ))
    .unwrap();
    let evidence_h = bridge_object_hash(&evidence);
    let patch = parse_term(r#"{:type :vcs/patch :v 1 :ops []}"#).unwrap();
    let patch_h = bridge_object_hash(&patch);
    let snapshot = parse_term(&format!(
        r#"{{:type :vcs/snapshot :v 1 :kind :package :pkg/name "serde" :pkg/version "1.0.217" :modules [] :obligations [core/obligation::external-provenance core/obligation::replayable-conversion] :meta {{:bridge/ecosystem "crates" :bridge/source "serde@1.0.217" :bridge/source-hash "{source_hash}" :bridge/provenance-root "{provenance_h}"}}}}"#
    ))
    .unwrap();
    let snapshot_h = bridge_object_hash(&snapshot);
    let commit = parse_term(&format!(
        r#"{{:type :vcs/commit :v 1 :parents [] :base nil :patch "{patch_h}" :result "{snapshot_h}" :obligations ["core/obligation::external-provenance" "core/obligation::replayable-conversion"] :evidence ["{evidence_h}"] :attestations [] :message "bridge crates serde 1.0.217"}}"#
    ))
    .unwrap();
    let signing_hash = gc_vcs::commit_signing_hash(&commit).unwrap();
    let message = gc_vcs::commit_attestation_message(&signing_hash);
    let signing_key = SigningKey::from_bytes(&[0x42; 32]);
    let public_key = signing_key
        .verifying_key()
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (public_key, signing_key.sign(&message).to_bytes())
}

fn bridge_object_hash(term: &Term) -> String {
    blake3::hash(print_term(term).as_bytes())
        .to_hex()
        .to_string()
}

fn mk_prog(op: &str, payload: &Term) -> (Vec<Term>, [u8; 32]) {
    // (def prog (core/effect::perform 'op (quote payload) (fn (r) (core/effect::pure r)))) prog
    let op_t = Term::list(vec![Term::symbol("quote"), Term::symbol(op)]);
    let payload_t = Term::list(vec![Term::symbol("quote"), payload.clone()]);
    let k = Term::list(vec![
        Term::symbol("fn"),
        Term::list(vec![Term::symbol("r")]),
        Term::list(vec![Term::symbol("core/effect::pure"), Term::symbol("r")]),
    ]);
    let perform = Term::list(vec![
        Term::symbol("core/effect::perform"),
        op_t,
        payload_t,
        k,
    ]);
    let forms = vec![
        Term::list(vec![Term::symbol("def"), Term::symbol("prog"), perform]),
        Term::symbol("prog"),
    ];
    let h = gc_coreform::hash_module(&forms);
    (forms, h)
}

fn mk_policy_artifact() -> Term {
    parse_term(
        r#"
        {
          :type :vcs/policy
          :v 1
          :name "policy:test"
          :refs { :frozen-prefixes [] }
          :classes {
            :dev  { :patterns ["refs/**/heads/*"] :exclude ["refs/**/heads/main"] :required-obligations [] }
            :main { :patterns ["refs/**/heads/main"] :required-obligations [core/obligation::unit-tests] :require-signatures false }
            :tags { :patterns ["refs/**/tags/*"] :required-obligations [core/obligation::unit-tests] :require-signatures false }
          }
        }
        "#,
    )
    .expect("policy term")
}

fn mk_policy_artifact_with_obligation_evidence_kinds() -> Term {
    parse_term(
        r#"
        {
          :type :vcs/policy
          :v 1
          :name "policy:test-kinds"
          :refs { :frozen-prefixes [] }
          :classes {
            :main {
              :patterns ["refs/**/heads/main"]
              :required-obligations [core/obligation::unit-tests]
              :obligation-evidence-kinds { core/obligation::unit-tests [:effect-log] }
              :require-signatures false
            }
          }
        }
        "#,
    )
    .expect("policy term")
}

fn mk_evidence_with_data(data_hex: &str) -> Term {
    parse_term(&format!(
        r#"{{
          :type :vcs/evidence
          :v 1
          :kind :unit-tests
          :inputs []
          :outputs []
          :data "{data_hex}"
        }}"#
    ))
    .expect("evidence term")
}

fn mk_evidence_of_kind(kind: &str) -> Term {
    parse_term(&format!(
        r#"{{
          :type :vcs/evidence
          :v 1
          :kind {kind}
          :inputs []
          :outputs []
          :data nil
        }}"#
    ))
    .expect("evidence term")
}

fn mk_patch_with_value(value_hex: &str) -> Term {
    parse_term(&format!(
        r#"{{
          :type :vcs/patch
          :v 1
          :ops [
            {{ :op :replace :path [] :value "{value_hex}" }}
          ]
        }}"#
    ))
    .expect("patch term")
}

fn mk_snapshot(module_hex: &str, module_h: [u8; 32]) -> Term {
    Term::Map(
        [
            (
                TermOrdKey(Term::symbol(":type")),
                Term::symbol(":vcs/snapshot"),
            ),
            (TermOrdKey(Term::symbol(":v")), Term::Int(1.into())),
            (TermOrdKey(Term::symbol(":kind")), Term::symbol(":package")),
            (
                TermOrdKey(Term::symbol(":pkg/name")),
                Term::Str("my-lib".to_string()),
            ),
            (
                TermOrdKey(Term::symbol(":pkg/version")),
                Term::Str("0.1.0".to_string()),
            ),
            (
                TermOrdKey(Term::symbol(":modules")),
                Term::Vector(vec![Term::Map(
                    [
                        (
                            TermOrdKey(Term::symbol(":path")),
                            Term::Str("m.gc".to_string()),
                        ),
                        (
                            TermOrdKey(Term::symbol(":hash")),
                            Term::Str(module_hex.to_string()),
                        ),
                        (
                            TermOrdKey(Term::symbol(":module-h")),
                            Term::Bytes(module_h.to_vec().into()),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                )]),
            ),
            (
                TermOrdKey(Term::symbol(":obligations")),
                Term::Vector(vec![Term::symbol("core/obligation::unit-tests")]),
            ),
        ]
        .into_iter()
        .collect(),
    )
}

fn mk_commit(result_hex: &str, patch_hex: &str, evidence_hex: &str) -> Term {
    parse_term(&format!(
        r#"{{
          :type :vcs/commit
          :v 1
          :parents []
          :target {{ :kind :package :name "my-lib" }}
          :base nil
          :patch "{patch_hex}"
          :result "{result_hex}"
          :obligations [core/obligation::unit-tests]
          :evidence ["{evidence_hex}"]
          :attestations []
          :message "sync test"
        }}"#
    ))
    .expect("commit term")
}

fn mk_open_commit(result_hex: &str, patch_hex: &str) -> Term {
    parse_term(&format!(
        r#"{{
          :type :vcs/commit
          :v 1
          :parents []
          :target {{ :kind :package :name "my-lib" }}
          :base nil
          :patch "{patch_hex}"
          :result "{result_hex}"
          :obligations []
          :evidence []
          :attestations []
          :message "open commit must be rejected"
          :undeclared-field true
        }}"#
    ))
    .expect("open commit term")
}

fn is_sealed_error(ctx: &EvalCtx, v: &Value, code: &str) -> bool {
    let Some(proto) = ctx.protocol else {
        return false;
    };
    let Value::Sealed { token, payload } = v else {
        return false;
    };
    if *token != proto.error {
        return false;
    }
    let Some(Term::Map(m)) = payload.as_ref().as_data() else {
        return false;
    };
    matches!(
        m.get(&TermOrdKey(Term::symbol(":error/code"))),
        Some(Term::Str(s)) if s == code
    )
}

fn mk_remote(id: &str) -> (String, String) {
    let remote = format!("inproc://{id}/");
    let allow = gc_registry::normalize_remote_base(&remote)
        .expect("normalize")
        .as_str()
        .to_string();
    (remote, allow)
}

#[path = "sync_registry/cases_a.rs"]
mod sync_registry_cases_a;

#[path = "sync_registry/cases_b.rs"]
mod sync_registry_cases_b;

#[path = "sync_registry/store_integrity.rs"]
mod sync_registry_store_integrity;
