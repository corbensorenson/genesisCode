#[test]
fn gcpm_migrate_creates_workspace_and_lock_from_package_manifest() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("lib.gc"), "(def lib::x 1)\nlib::x\n").unwrap();
    fs::write(
        dir.join("package.toml"),
        r#"
name = "mini"
version = "0.1.0"
obligations = []
dependencies = [{ name = "dep", path = "deps/dep", hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }]

[[modules]]
path = "lib.gc"
"#,
    )
    .unwrap();
    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "migrate",
            "--pkg",
            "package.toml",
            "--workspace",
            "mono",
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
        Some("genesis/pkg-migrate-v0.1")
    );
    let ws_src = fs::read_to_string(dir.join("genesis.workspace.toml")).unwrap();
    assert!(ws_src.contains("workspace = \"mono\""));
    assert!(ws_src.contains("path = \".\""));
    assert!(ws_src.contains("[tasks.\"pack\"]"));
    assert!(ws_src.contains("[tasks.\"test\"]"));

    let lock_src = fs::read_to_string(dir.join("genesis.lock")).unwrap();
    assert!(lock_src.contains("\"dep\" ="));
    assert!(
        lock_src
            .contains("snapshot:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
    );
    let report = parse_coreform_value_map(&out);
    assert_eq!(
        report
            .get(&TermOrdKey(Term::symbol(":dep-count")))
            .and_then(|term| match term {
                Term::Int(value) => value.to_string().parse::<i64>().ok(),
                _ => None,
            }),
        Some(1)
    );
}

#[test]
fn gcpm_migrate_defaults_name_and_filters_unusable_dependency_hashes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("lib.gc"), "(def lib::x 1)\nlib::x\n").unwrap();
    fs::write(
        dir.join("package.toml"),
        r#"
name = "mini"
version = "0.1.0"
obligations = []
dependencies = [
  { name = "good", path = "deps/good", hash = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" },
  { name = "bad", path = "deps/bad", hash = "not-a-snapshot" },
  { name = "local", path = "deps/local" },
]

[[modules]]
path = "lib.gc"
"#,
    )
    .unwrap();
    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["migrate", "--pkg", "package.toml"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let workspace = WorkspaceConfig::load(&dir.join("genesis.workspace.toml")).unwrap();
    assert_eq!(workspace.workspace, "mini");
    assert_eq!(workspace.members[0].path, ".");
    let lock = GenesisLock::load(&dir.join("genesis.lock")).unwrap();
    assert_eq!(lock.workspace, "mini");
    assert_eq!(lock.requirements.len(), 1);
    assert_eq!(
        lock.requirements["good"].selector,
        "snapshot:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    );
    let report = parse_coreform_value_map(&out);
    assert_eq!(
        report
            .get(&TermOrdKey(Term::symbol(":dep-count")))
            .and_then(|term| match term {
                Term::Int(value) => value.to_string().parse::<i64>().ok(),
                _ => None,
            }),
        Some(3)
    );
}

#[test]
fn gcpm_migrate_rejects_empty_workspace_without_writes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("package.toml"),
        "name = \"mini\"\nversion = \"0.1.0\"\nmodules = []\nobligations = []\n",
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["migrate", "--workspace", ""])
        .assert()
        .failure();
    assert!(!dir.join("genesis.lock").exists());
    assert!(!dir.join("genesis.workspace.toml").exists());
}

#[test]
fn gcpm_migrate_preflights_all_destinations_before_writing() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("package.toml"),
        "name = \"mini\"\nversion = \"0.1.0\"\nmodules = []\nobligations = []\n",
    )
    .unwrap();
    fs::create_dir(dir.join("blocked-workspace")).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "migrate",
            "--lock",
            "nested/genesis.lock",
            "--workspace-file",
            "blocked-workspace",
        ])
        .assert()
        .failure();
    assert!(!dir.join("nested").exists());

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "migrate",
            "--lock",
            "same.toml",
            "--workspace-file",
            "same.toml",
        ])
        .assert()
        .failure();
    assert!(!dir.join("same.toml").exists());
}

#[test]
fn gcpm_test_alias_runs_package_obligations() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("lib.gc"), "(def mini::x 1)\nmini::x\n").unwrap();
    fs::write(
        dir.join("package.toml"),
        r#"
name = "mini"
version = "0.1.0"
obligations = []
dependencies = []

[[modules]]
path = "lib.gc"
"#,
    )
    .unwrap();
    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "pack", "--pkg", "package.toml"])
        .assert()
        .success();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["test", "--pkg", "package.toml"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/test-v0.2")
    );
    assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
}

#[test]
fn gcpm_run_executes_workspace_task_without_shell_glue() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("lib.gc"), "(def mini::x 1)\nmini::x\n").unwrap();
    fs::write(
        dir.join("package.toml"),
        r#"
name = "mini"
version = "0.1.0"
obligations = []
dependencies = []

[[modules]]
path = "lib.gc"
"#,
    )
    .unwrap();
    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "pack", "--pkg", "package.toml"])
        .assert()
        .success();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "migrate",
            "--pkg",
            "package.toml",
            "--workspace",
            "mono",
            "--registry-default",
            "gen://registry",
        ])
        .assert()
        .success();

    let mut ws_src = fs::read_to_string(dir.join("genesis.workspace.toml")).unwrap();
    ws_src.push_str(
        r#"
[tasks."build-local"]
cmd = "build"
pkg = "package.toml"

[tasks."lint-local"]
cmd = "lint"
pkg = "package.toml"
"#,
    );
    fs::write(dir.join("genesis.workspace.toml"), ws_src).unwrap();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "test"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/test-v0.2")
    );
    assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));

    let out_build = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "build-local"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let vb: serde_json::Value = serde_json::from_slice(&out_build).unwrap();
    assert_eq!(
        vb.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pack-v0.2")
    );

    let out_lint = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "lint-local"])
        .assert()
        .code(30)
        .get_output()
        .stdout
        .clone();
    let vl: serde_json::Value = serde_json::from_slice(&out_lint).unwrap();
    assert_eq!(
        vl.get("kind").and_then(|x| x.as_str()),
        Some("genesis/typecheck-v0.2")
    );
}

#[test]
fn gcpm_run_fails_closed_on_incompatible_workspace_runtime_backend_profile() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("module.gc"), "(def m::x 1)\nm::x\n").unwrap();
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[defaults]
policy = "policy:default-v0.1"
runtime_backend = "backend"

[tasks."eval-local"]
cmd = "eval"
file = "module.gc"
"#,
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "eval-local"])
        .assert()
        .code(10)
        .stdout(predicates::str::contains(
            "incompatible with active runtime backend profile",
        ));
}

#[test]
fn gcpm_run_selection_masks_invalid_lower_precedence_backend() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("module.gc"), "(def m::x 1)\nm::x\n").unwrap();
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[defaults]
runtime_backend = "invalid-default"

[profiles."dev"]
caps_policy = "caps.toml"
runtime_backend = "  PROFILE-HEADLESS  "

[tasks."eval-local"]
cmd = "eval"
file = "module.gc"
"#,
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "eval-local"])
        .assert()
        .success();
}

#[test]
fn gcpm_run_invalid_selected_backend_rejects_before_task_resolution() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[profiles."dev"]
caps_policy = "caps.toml"
runtime_backend = "invalid-profile"

[tasks."must-not-resolve"]
cmd = "unsupported-if-reached"
"#,
    )
    .unwrap();

    let output = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "must-not-resolve"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("core/pkg/bad-workspace-env-selection"));
    assert!(!output.contains("unsupported task cmd"));
}

#[test]
fn gcpm_run_selfhost_authority_rejects_unsupported_task_command() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[tasks."unsupported"]
cmd = "  HOST-SHELL  "
file = "must-not-run.gc"
"#,
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "unsupported"])
        .assert()
        .failure()
        .stdout(predicates::str::contains("core/pkg/bad-workspace-task"))
        .stdout(predicates::str::contains(
            "unsupported workspace task command",
        ));
}

#[test]
fn gcpm_run_selfhost_authority_rejects_ignored_package_arguments() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[tasks."must-not-pack"]
cmd = "build"
pkg = "missing-package.toml"
args = ["--caps", "must-not-be-ignored.toml"]
"#,
    )
    .unwrap();

    let output = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "must-not-pack"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("core/pkg/bad-workspace-task"));
    assert!(output.contains("--caps is unsupported for this task action"));
    assert!(!output.contains("package io error"));
}

#[test]
fn gcpm_run_selfhost_authority_rejects_unavailable_engine_before_file_access() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"
version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."
role = "root"

[tasks."must-not-eval"]
cmd = "eval"
file = "missing.gc"
args = ["--engine", "  RUST  "]
"#,
    )
    .unwrap();

    let output = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "must-not-eval"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("core/pkg/bad-workspace-task"));
    assert!(output.contains("--engine is unavailable in the active executable"));
    assert!(!output.contains("missing.gc"));
}
