use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use serde_json::Value as JsonValue;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

mod support;

fn build_selfhost_artifact(dir: &std::path::Path) -> std::path::PathBuf {
    support::copy_repo_toolchain_artifact(dir)
}

fn assert_not_unsupported_selfhost_only(stderr: &[u8]) {
    let s = String::from_utf8_lossy(stderr);
    assert!(
        !s.contains("selfhost-only mode currently supports only"),
        "unexpected selfhost-only unsupported-cmd gate error: {s}"
    );
}

fn write_effect_caps(dir: &Path, allow: &[&str]) -> PathBuf {
    let caps = dir.join("caps.toml");
    let mut s = String::new();
    s.push_str("allow = [");
    for (i, op) in allow.iter().enumerate() {
        if i != 0 {
            s.push_str(", ");
        }
        s.push('"');
        s.push_str(op);
        s.push('"');
    }
    s.push_str(
        r#"]

[store]
dir = "./.genesis/store"

[refs]
path = "./.genesis/refs.gc"

[op."core/pkg-low::add"]
base_dir = "."

[op."core/pkg-low::lock"]
base_dir = "."

[op."core/pkg-low::update"]
base_dir = "."

[op."core/pkg-low::save-lock"]
base_dir = "."
create_dirs = true

[op."core/pkg-low::load-lock"]
base_dir = "."
"#,
    );
    std::fs::write(&caps, s).unwrap();
    caps
}

fn store_put(dir: &Path, caps: &Path, term_src: &str, filename: &str) -> String {
    std::fs::write(dir.join(filename), term_src).unwrap();
    String::from_utf8(
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["--selfhost-only", "store", "--caps"])
            .arg(caps)
            .args(["put", "--input", filename])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string()
}

fn write_sync_caps(dir: &Path) -> PathBuf {
    let caps = dir.join("caps_sync.toml");
    std::fs::write(
        &caps,
        r#"
allow = ["core/sync::pull"]

[store]
dir = "./.genesis/store"

[refs]
path = "./.genesis/refs.gc"

[op."core/sync::pull"]
remote_allow = ["file://"]
"#,
    )
    .unwrap();
    caps
}

fn write_vcs_caps(dir: &Path) -> PathBuf {
    let caps = dir.join("caps_vcs.toml");
    std::fs::write(
        &caps,
        r#"
allow = ["core/vcs-low::log", "core/store::get", "core/refs::get", "core/refs::list"]

[store]
dir = "./.genesis/store"

[refs]
path = "./.genesis/refs.gc"
"#,
    )
    .unwrap();
    caps
}

#[test]
fn selfhost_only_rejects_rust_engine_for_fmt() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def x 1)\n").unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "fmt",
            file.to_str().unwrap(),
            "--engine",
            "rust",
        ])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains(
            "invalid value 'rust' for '--engine <ENGINE>'",
        ))
        .stderr(predicate::str::contains("expected `selfhost`"));
}

#[test]
fn selfhost_only_rejects_non_artifact_bootstrap_mode() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def x 1)\n").unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-bootstrap",
            "embedded",
            "fmt",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
        ])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains("invalid value 'embedded'"))
        .stderr(predicate::str::contains("artifact-only"));
}

#[test]
fn selfhost_only_runtime_commands_resolve_workspace_pinned_artifact() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def x 1)\n").unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "fmt",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_fmt_selfhost_with_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def  x 1)\n x\n").unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--no-step-limit",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "fmt",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_runtime_json_reports_explicit_artifact_identity() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "1\n").unwrap();

    let out = cargo_bin_cmd!("genesis")
        .args([
            "--json",
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "eval",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: JsonValue = serde_json::from_slice(&out).unwrap();
    let art = &v["data"]["selfhost_artifact"];
    assert_eq!(art["source"].as_str(), Some("explicit"), "{v}");
    assert!(
        art["path"].as_str().is_some_and(|s| !s.is_empty()),
        "missing artifact path in {v}"
    );
    assert!(
        art["hash"].as_str().is_some_and(|s| s.len() == 64),
        "missing artifact hash in {v}"
    );
}

#[test]
fn selfhost_only_accepts_selfhost_artifact_and_keygen() {
    let dir = tempdir().unwrap();
    let bootstrap = build_selfhost_artifact(dir.path());
    let out_artifact = dir.path().join("toolchain.gc");

    let artifact_out = cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-artifact",
            bootstrap.to_str().unwrap(),
            "selfhost-artifact",
            "--out",
            out_artifact.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&artifact_out.stderr);
    assert!(out_artifact.exists());

    let out_key = dir.path().join("key.toml");
    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "keygen",
            "--out",
            out_key.to_str().unwrap(),
        ])
        .assert()
        .success();
    assert!(out_key.exists());
}

#[test]
fn selfhost_only_accepts_sign_transparency_verify_command_families() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key.toml");
    cargo_bin_cmd!("genesis")
        .args(["--selfhost-only", "keygen", "--out"])
        .arg(&key)
        .assert()
        .success();
    let missing_pkg = dir.path().join("missing-package.toml");
    let acceptance = "0".repeat(64);

    let sign_out = cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "sign",
            "--pkg",
            missing_pkg.to_str().unwrap(),
            "--key",
            key.to_str().unwrap(),
            "--acceptance",
        ])
        .arg(&acceptance)
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&sign_out.stderr);
    assert!(!sign_out.status.success());

    let tv_out = cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "transparency-verify",
            "--pkg",
            missing_pkg.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&tv_out.stderr);
    assert!(!tv_out.status.success());

    let verify_out = cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "verify",
            "--pkg",
            missing_pkg.to_str().unwrap(),
            "--acceptance",
        ])
        .arg(&acceptance)
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&verify_out.stderr);
    assert!(!verify_out.status.success());
}

#[test]
fn selfhost_only_accepts_policy_command_family() {
    let dir = tempdir().unwrap();
    let policies = dir.path().join("policies.toml");

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "policy", "list", "--policies"])
        .arg(&policies)
        .assert()
        .success();

    let show_out = cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args([
            "--selfhost-only",
            "policy",
            "show",
            "policy:missing",
            "--policies",
        ])
        .arg(&policies)
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&show_out.stderr);
    assert!(!show_out.status.success());

    let set_default_out = cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args([
            "--selfhost-only",
            "policy",
            "set-default",
            "policy:missing",
            "--policies",
        ])
        .arg(&policies)
        .output()
        .unwrap();
    assert_not_unsupported_selfhost_only(&set_default_out.stderr);
    assert!(!set_default_out.status.success());
}

#[test]
fn selfhost_only_accepts_store_refs_pkg_and_gc() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &[
            "core/store::put",
            "core/refs::get",
            "core/pkg-low::save-lock",
            "core/pkg-low::load-lock",
            "core/gc-low::pin",
        ],
    );
    let term = dir.path().join("value.gc");
    std::fs::write(&term, "{:hello true}\n").unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "store", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["put", "--input"])
        .arg(term.to_str().unwrap())
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "refs", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["get", "refs/heads/main"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["list"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "gc", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["pin", "refs/heads/main", "--pins", ".genesis/pins.toml"])
        .assert()
        .success();
}

#[test]
fn selfhost_only_pkg_update_uses_pkg_low_caps_only() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &[
            "core/pkg-low::save-lock",
            "core/pkg-low::load-lock",
            "core/pkg-low::update",
        ],
    );

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["update", "--lock", "genesis.lock"])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_gcpm_alias_command_group() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &["core/pkg-low::save-lock", "core/pkg-low::load-lock"],
    );

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "gcpm", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "gcpm", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["list"])
        .assert()
        .success();
}

#[test]
fn gcpm_alias_preserves_pkg_json_kind_contract() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &["core/pkg-low::save-lock", "core/pkg-low::load-lock"],
    );

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--json", "--selfhost-only", "gcpm", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: JsonValue = serde_json::from_slice(&out).unwrap();
    let kind = v.get("kind").and_then(JsonValue::as_str).unwrap();
    assert_eq!(kind, "genesis/pkg-init-v0.1");
}

#[test]
fn selfhost_only_pkg_lock_non_strict_uses_pkg_low_caps_only() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &[
            "core/store::put",
            "core/store::get",
            "core/pkg-low::save-lock",
            "core/pkg-low::load-lock",
            "core/pkg-low::add",
            "core/pkg-low::lock",
        ],
    );

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success();

    let snapshot_h = store_put(
        dir.path(),
        &caps,
        r#"{:type :vcs/snapshot :v 1 :kind :package :pkg/name "dep" :pkg/version "0" :modules [] :obligations []}"#,
        "dep_snapshot.gc",
    );

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["add", &format!("dep@snapshot:{snapshot_h}")])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["lock", "--lock", "genesis.lock"])
        .assert()
        .success();
}

#[test]
fn selfhost_only_pkg_lock_strict_uses_pkg_low_caps_only() {
    let dir = tempdir().unwrap();
    let caps = write_effect_caps(
        dir.path(),
        &[
            "core/pkg-low::save-lock",
            "core/pkg-low::load-lock",
            "core/pkg-low::add",
            "core/pkg-low::lock",
            "core/store::put",
            "core/store::get",
        ],
    );

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["init", "--workspace", "ws"])
        .assert()
        .success();

    let snapshot_file = dir.path().join("snapshot.gc");
    std::fs::write(
        &snapshot_file,
        r#"{:type :vcs/snapshot :v 1 :kind :package :pkg/name "dep" :pkg/version "0" :modules [] :obligations []}"#,
    )
    .unwrap();

    let put_out = cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "store", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["put", "--input", "snapshot.gc"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let snapshot_h = String::from_utf8(put_out).unwrap().trim().to_string();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["add", &format!("dep@snapshot:{snapshot_h}")])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "pkg", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["lock", "--strict", "--lock", "genesis.lock"])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_sync_command_group() {
    let dir = tempdir().unwrap();
    let caps = write_sync_caps(dir.path());
    let remote = format!("file://{}", dir.path().join("remote-registry").display());
    let root_h = "0".repeat(64);

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "sync", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["pull", "--remote"])
        .arg(remote)
        .args(["--root"])
        .arg(&root_h)
        .assert()
        .failure()
        .code(20);
}

#[test]
fn selfhost_only_accepts_policy_command_group() {
    let dir = tempdir().unwrap();
    let policies = dir.path().join("policies.toml");
    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "policy", "list", "--policies"])
        .arg(&policies)
        .assert()
        .success()
        .stdout(predicate::str::contains("default"));
}

#[test]
fn selfhost_only_accepts_vcs_command_group() {
    let dir = tempdir().unwrap();
    let caps = write_vcs_caps(dir.path());
    let root_h = "0".repeat(64);

    cargo_bin_cmd!("genesis")
        .current_dir(dir.path())
        .args(["--selfhost-only", "vcs", "--caps"])
        .arg(caps.to_str().unwrap())
        .args(["log"])
        .arg(&root_h)
        .assert()
        .failure()
        .code(20);
}

#[test]
fn selfhost_only_rejects_rust_engine_for_optimize() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def x 1)\nx\n").unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "optimize",
            file.to_str().unwrap(),
            "--engine",
            "rust",
        ])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains(
            "invalid value 'rust' for '--engine <ENGINE>'",
        ))
        .stderr(predicate::str::contains("expected `selfhost`"));
}

#[test]
fn selfhost_only_rejects_rust_coreform_frontend_for_pack() {
    let pkg = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/spec/pkg_basic/package.toml"
    );

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--coreform-frontend",
            "rust",
            "pack",
            "--pkg",
            pkg,
        ])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains(
            "invalid value 'rust' for '--coreform-frontend <COREFORM_FRONTEND>'",
        ))
        .stderr(predicate::str::contains("expected `selfhost`"));
}

#[test]
fn selfhost_only_accepts_typecheck_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let pkg = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/spec/pkg_basic/package.toml"
    );

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--no-step-limit",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "typecheck",
            "--pkg",
            pkg,
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_test_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let pkg = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/spec/pkg_basic/package.toml"
    );

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "test",
            "--pkg",
            pkg,
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_apply_patch_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/spec/pkg_basic"
    ));
    for name in ["basic.gc", "caps.toml", "package.toml", "pure.gcpatch"] {
        std::fs::copy(fixture.join(name), dir.path().join(name)).unwrap();
    }
    let patch = dir.path().join("pure.gcpatch");
    let pkg = dir.path().join("package.toml");

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "apply-patch",
            patch.to_str().unwrap(),
            "--pkg",
            pkg.to_str().unwrap(),
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_pack_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/spec/pkg_basic"
    ));
    for name in ["basic.gc", "caps.toml", "package.toml"] {
        std::fs::copy(fixture.join(name), dir.path().join(name)).unwrap();
    }
    let pkg = dir.path().join("package.toml");

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "pack",
            "--pkg",
            pkg.to_str().unwrap(),
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_vcs_hash_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let file = dir.path().join("m.gc");
    std::fs::write(&file, "(def x 1)\nx\n").unwrap();

    let out = cargo_bin_cmd!("genesis")
        .args([
            "--json",
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "vcs",
            "hash",
            "--in",
            file.to_str().unwrap(),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: JsonValue = serde_json::from_slice(&out).unwrap();
    let kind = v
        .get("data")
        .and_then(|d| d.get("hash_kind"))
        .and_then(JsonValue::as_str)
        .unwrap();
    assert_eq!(kind, "module");
}

#[test]
fn selfhost_only_accepts_explain_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let file = dir.path().join("m.gc");
    std::fs::write(
        &file,
        r#"
          (def c (core/contract::make (fn (msg) nil) nil {}))
          c
        "#,
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .args([
            "--selfhost-only",
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "--no-step-limit",
            "explain",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
            "--contract",
            "c",
            "--msg",
            "(msg foo nil)",
        ])
        .assert()
        .success();
}

#[test]
fn selfhost_only_accepts_run_and_replay_with_selfhost_artifact() {
    let dir = tempdir().unwrap();
    let artifact = build_selfhost_artifact(dir.path());
    let fixture = support::repo_root().join("examples/canonical_language/v0.1/pairs/replay/valid");
    for name in ["program.gc", "caps.toml", "data.txt"] {
        std::fs::copy(fixture.join(name), dir.path().join(name)).unwrap();
    }
    let cli = || {
        let mut command = cargo_bin_cmd!("genesis");
        command
            .current_dir(dir.path())
            .env("GENESIS_ALLOW_RUST_ENGINE", "0")
            .args(["--json", "--selfhost-only", "--selfhost-artifact"])
            .arg(&artifact);
        command
    };
    let log = dir.path().join("structural.gclog");
    let run = cli()
        .args(["run", "program.gc", "--caps", "caps.toml", "--log"])
        .arg(&log)
        .assert()
        .success();
    let run: JsonValue = serde_json::from_slice(&run.get_output().stdout).unwrap();
    assert_eq!(run["data"]["value"], "22");
    assert_eq!(run["data"]["entries"], 1);

    let read_log = |path: &Path| {
        let source = std::fs::read_to_string(path).unwrap();
        gc_effects::EffectLog::from_term(&gc_coreform::parse_term(&source).unwrap()).unwrap()
    };
    let structural = read_log(&log);
    let legacy_log = fixture.join("run.gclog");
    let legacy = read_log(&legacy_log);
    assert_eq!(structural.version, gc_effects::GCLOG_CURRENT_VERSION);
    assert_eq!(legacy.version, 3);
    assert_eq!(structural.program_hash, legacy.program_hash);
    let [entry] = structural.entries.as_slice() else {
        panic!("expected exactly one structural replay entry");
    };
    let reference = &legacy.entries[0];
    assert_ne!(entry.payload_h, reference.payload_h);
    assert_ne!(entry.cont_h, reference.cont_h);
    assert_ne!(entry.req_h, reference.req_h);
    assert_ne!(entry.resp_h, reference.resp_h);

    std::fs::remove_file(dir.path().join("data.txt")).unwrap();
    let migrated = dir.path().join("migrated.gclog");
    let original = std::fs::read(&legacy_log).unwrap();
    let migrate = |archive: &Path, destination: &Path| {
        let mut command = cli();
        command.args(["replay", "program.gc", "--log"]).arg(archive);
        command.arg("--migrate-to").arg(destination);
        command
    };
    let replay = migrate(&legacy_log, &migrated).assert().success();
    let replay: JsonValue = serde_json::from_slice(&replay.get_output().stdout).unwrap();
    assert_eq!(replay["data"]["value"], "22");
    let fresh = std::fs::read(&log).unwrap();
    assert_eq!(fresh, std::fs::read(&migrated).unwrap());
    let replay = cli()
        .args(["replay", "program.gc", "--log"])
        .arg(&migrated)
        .assert()
        .success();
    let replay: JsonValue = serde_json::from_slice(&replay.get_output().stdout).unwrap();
    assert_eq!(replay["data"]["value"], "22");

    migrate(&legacy_log, &migrated).assert().code(70);
    assert_eq!(original, std::fs::read(&legacy_log).unwrap());
    assert_eq!(fresh, std::fs::read(&migrated).unwrap());

    let v4_archive = support::repo_root()
        .join("crates/gc_cli/tests/cli_selfhost_only/effect_log_history/canonical-read-v4.gclog");
    let v4_destination = dir.path().join("migrated-v4.gclog");
    let archived_v4 = read_log(&v4_archive);
    assert_eq!(archived_v4.version, 4);
    migrate(&v4_archive, &v4_destination).assert().success();
    let mut migrated_v4 = read_log(&v4_destination);
    assert_eq!(migrated_v4.toolchain, archived_v4.toolchain);
    // Migration preserves the source's WASI toolchain provenance.
    migrated_v4.toolchain = structural.toolchain;
    assert_eq!(
        fresh,
        (migrated_v4.to_string_canonical() + "\n").into_bytes()
    );

    let refused = dir.path().join("refused.gclog");
    cli()
        .args(["replay", "program.gc", "--log"])
        .arg(fixture.parent().unwrap().join("invalid/run.gclog"))
        .arg("--migrate-to")
        .arg(&refused)
        .assert()
        .code(40);
    assert!(!refused.exists());

    let historical = dir.path().join("historical.gclog");
    std::fs::write(
        &historical,
        include_bytes!("cli_selfhost_only/effect_log_history/canonical-read.gclog"),
    )
    .unwrap();
    let refusal = cli()
        .args(["replay", "program.gc", "--log"])
        .arg(&historical)
        .assert()
        .code(40);
    let refusal: JsonValue = serde_json::from_slice(&refusal.get_output().stdout).unwrap();
    assert_eq!(refusal["error"]["code"], "replay/mismatch");
    assert_eq!(
        refusal["error"]["context"]["facts"]["authority_code"],
        "replay/historical-log-profile"
    );
}

#[path = "cli_selfhost_only/tail.rs"]
mod cli_selfhost_only_tail;
