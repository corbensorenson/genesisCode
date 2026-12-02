use std::fs;
use std::path::PathBuf;
use std::process::Command;

use assert_cmd::cargo::cargo_bin_cmd;
use gc_coreform::{Term, TermOrdKey};
use gc_pkg::{GenesisLock, WorkspaceConfig};

#[path = "support/pkg_workspace_test_support.rs"]
mod pkg_workspace_test_support;
use pkg_workspace_test_support::{
    map_map, map_string, parse_coreform_value_map, put_remote_artifact, write_caps,
    write_caps_with_store_remote,
};

fn is_hex_64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_zip_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04"
}

fn is_wasm_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[..4] == b"\0asm" && &bytes[4..8] == b"\x01\x00\x00\x00"
}

#[test]
fn gcpm_new_creates_workspace_descriptor_and_lock() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ws",
            "--policy",
            "policy:default-v0.1",
            "--registry-default",
            "gen://registry",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pkg-new-v0.1")
    );
    assert!(dir.join("genesis.lock").exists());
    assert!(dir.join("genesis.workspace.toml").exists());
    let ws_src = fs::read_to_string(dir.join("genesis.workspace.toml")).unwrap();
    assert!(ws_src.contains("[[members]]"));
    assert!(ws_src.contains("[profiles.\"dev\"]"));
    assert!(ws_src.contains("runtime_backend ="));
    let report = parse_coreform_value_map(&out);
    assert_eq!(
        map_string(&report, ":workspace-h"),
        blake3::hash(ws_src.as_bytes()).to_hex().to_string()
    );
    let lock_src = fs::read_to_string(dir.join("genesis.lock")).unwrap();
    assert_eq!(
        map_string(&report, ":lock-h"),
        blake3::hash(lock_src.as_bytes()).to_hex().to_string()
    );
}

#[test]
fn gcpm_new_preserves_member_order_and_closed_profiles() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ordered",
            "--policy",
            "policy:ordered-v0.1",
            "--registry-default",
            "gen://ordered",
            "--member",
            " \u{2003}alpha\u{2003} = \u{3000}packages/a\u{00a0}",
            "--member",
            "nested/packages/beta",
        ])
        .assert()
        .success();

    let workspace = WorkspaceConfig::load(&dir.join("genesis.workspace.toml")).unwrap();
    assert_eq!(workspace.workspace, "ordered");
    assert_eq!(workspace.members.len(), 2);
    assert_eq!(workspace.members[0].name, "alpha");
    assert_eq!(workspace.members[0].path, "packages/a");
    assert_eq!(workspace.members[0].role.as_deref(), Some("package"));
    assert_eq!(workspace.members[1].name, "beta");
    assert_eq!(workspace.members[1].path, "nested/packages/beta");
    assert_eq!(workspace.members[1].role.as_deref(), Some("package"));
    assert_eq!(
        workspace
            .profiles
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["ci", "dev", "release"]
    );
    assert!(workspace.tasks.is_empty());
    let lock = GenesisLock::load(&dir.join("genesis.lock")).unwrap();
    assert_eq!(lock.version, 2);
    assert!(lock.requirements.is_empty());
    assert!(lock.locked.is_empty());
    assert!(lock.artifacts.is_empty());
}

#[test]
fn gcpm_new_toml_escapes_dynamic_values_losslessly() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    let workspace_name = "ws\"\\\nname\u{0008}\u{000c}\u{001f}\u{008e}";
    let policy = "policy:\"quoted\\\n-v0.1";
    let registry = "gen://registry/\"quoted\\\n";
    let named_member = "member\"\\=packages/line\npath";
    let path_member = "nested/so\"lo\\dir";

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["new", "--workspace", workspace_name, "--policy", policy])
        .args(["--registry-default", registry])
        .args(["--member", named_member, "--member", path_member])
        .assert()
        .success();

    let workspace = WorkspaceConfig::load(&dir.join("genesis.workspace.toml")).unwrap();
    let workspace_src = fs::read_to_string(dir.join("genesis.workspace.toml")).unwrap();
    assert!(
        workspace_src.contains("workspace = \"ws\\\"\\\\\\nname\\u0008\\u000C\\u001F\\u008E\"")
    );
    assert_eq!(workspace.workspace, workspace_name);
    assert_eq!(workspace.defaults.policy.as_deref(), Some(policy));
    assert_eq!(workspace.defaults.registry.as_deref(), Some(registry));
    assert_eq!(workspace.members[0].name, "member\"\\");
    assert_eq!(workspace.members[0].path, "packages/line\npath");
    assert_eq!(workspace.members[1].name, "so\"lo\\dir");
    assert_eq!(workspace.members[1].path, path_member);
    let lock = GenesisLock::load(&dir.join("genesis.lock")).unwrap();
    assert_eq!(lock.workspace, workspace_name);
    assert_eq!(lock.policy, policy);
    assert_eq!(
        lock.registries.get("default").map(String::as_str),
        Some(registry)
    );
}

#[test]
fn gcpm_new_rejects_malformed_member_without_writes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["new", "--workspace", "ws", "--member", "="])
        .assert()
        .failure();

    assert!(!dir.join("genesis.lock").exists());
    assert!(!dir.join("genesis.workspace.toml").exists());
}

#[test]
fn gcpm_new_rejects_identical_destinations_without_writes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ws",
            "--lock",
            "state.toml",
            "--workspace-file",
            "state.toml",
        ])
        .assert()
        .failure();

    assert!(!dir.join("state.toml").exists());
}

#[cfg(unix)]
#[test]
fn gcpm_new_preflights_workspace_symlink_before_lock_write() {
    use std::os::unix::fs::symlink;

    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("workspace-target.toml"), "sentinel\n").unwrap();
    symlink("workspace-target.toml", dir.join("workspace-link.toml")).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ws",
            "--workspace-file",
            "workspace-link.toml",
        ])
        .assert()
        .failure();

    assert!(!dir.join("genesis.lock").exists());
    assert_eq!(
        fs::read_to_string(dir.join("workspace-target.toml")).unwrap(),
        "sentinel\n"
    );
}

#[test]
fn gcpm_remove_deletes_requirement_and_locked_entry() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    fs::write(
        dir.join("genesis.lock"),
        r#"
version = 1
workspace = "ws"
policy = "policy:default-v0.1"

[requirements]
"dep" = { selector = "snapshot:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", update_policy = "manual", registry = "default" }
"keep" = { selector = "snapshot:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", update_policy = "auto", registry = "mirror", strategy = "pinned" }

[locked]
"dep" = { snapshot = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", source_selector = "snapshot:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
"keep" = { commit = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", snapshot = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", source_selector = "snapshot:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", resolved_ref = "refs/tags/v1.0.0", exports_hash = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", registry = "mirror", environment_fingerprint = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc" }

[artifacts]
receipt = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
"#,
    )
    .unwrap();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "dep", "--lock", "genesis.lock"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pkg-remove-v0.1")
    );
    assert_eq!(
        v.pointer("/data/value")
            .and_then(|x| x.as_str())
            .map(|s| s.contains(":removed true")),
        Some(true)
    );
    let lock_src = fs::read_to_string(dir.join("genesis.lock")).unwrap();
    assert!(!lock_src.contains("\"dep\" ="));
    assert!(lock_src.contains("\"keep\" ="));
    assert!(lock_src.contains("environment_fingerprint = \"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\""));
    assert!(
        lock_src.contains(
            "commit = \"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\""
        )
    );
    assert!(lock_src.contains("resolved_ref = \"refs/tags/v1.0.0\""));
    assert!(lock_src.contains(
        "exports_hash = \"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\""
    ));
    assert!(lock_src.contains(
        "receipt = \"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\""
    ));
}

#[test]
fn gcpm_remove_absent_name_is_canonical_noop() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.lock"),
        "version = 2\nworkspace = \"ws\"\npolicy = \"policy:default-v0.1\"\n\n[requirements]\n\n[locked]\n\n",
    )
    .unwrap();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "absent", "--lock", "genesis.lock"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        value
            .pointer("/data/value")
            .and_then(|item| item.as_str())
            .map(|item| item.contains(":removed false")),
        Some(true)
    );
}

#[test]
fn gcpm_remove_rejects_empty_name_without_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    let body = "version = 2\nworkspace = \"ws\"\npolicy = \"policy:default-v0.1\"\n\n[requirements]\n\n[locked]\n\n";
    fs::write(dir.join("genesis.lock"), body).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "", "--lock", "genesis.lock"])
        .assert()
        .failure();

    assert_eq!(fs::read_to_string(dir.join("genesis.lock")).unwrap(), body);
}

#[test]
fn gcpm_remove_rejects_semantically_invalid_lock_without_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    let body = r#"version = 2
workspace = "ws"
policy = "policy:default-v0.1"

[requirements]
dep = { selector = "snapshot:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", update_policy = 7 }

[locked]
"#;
    fs::write(dir.join("genesis.lock"), body).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "dep", "--lock", "genesis.lock"])
        .assert()
        .failure();

    assert_eq!(fs::read_to_string(dir.join("genesis.lock")).unwrap(), body);
}

#[test]
fn gcpm_remove_rejects_oversized_lock_without_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    let body = vec![b'x'; (4 * 1024 * 1024) + 1];
    fs::write(dir.join("genesis.lock"), &body).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "dep", "--lock", "genesis.lock"])
        .assert()
        .failure();

    assert_eq!(fs::read(dir.join("genesis.lock")).unwrap(), body);
}

#[cfg(unix)]
#[test]
fn gcpm_remove_rejects_lock_symlink_without_write() {
    use std::os::unix::fs::symlink;

    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    let body = "version = 2\nworkspace = \"ws\"\npolicy = \"policy:default-v0.1\"\n\n[requirements]\n\n[locked]\n\n";
    fs::write(dir.join("target.lock"), body).unwrap();
    symlink("target.lock", dir.join("genesis.lock")).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["remove", "absent", "--lock", "genesis.lock"])
        .assert()
        .failure();

    assert_eq!(fs::read_to_string(dir.join("target.lock")).unwrap(), body);
}

// Keep these cases in this integration crate so test names and filters stay stable.
include!("cli_pkg_workspace/build_targets.rs");
include!("cli_pkg_workspace/migration_and_tasks.rs");
include!("cli_pkg_workspace/environments.rs");
include!("cli_pkg_workspace/runtime_profiles.rs");
