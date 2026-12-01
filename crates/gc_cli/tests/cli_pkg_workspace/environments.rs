#[test]
fn gcpm_env_materializes_deterministic_profile_record() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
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
        .success();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pkg-env-v0.1")
    );
    let env_root = dir.join(".genesis").join("env");
    assert!(env_root.exists());
    let entries: Vec<_> = fs::read_dir(&env_root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].join("env.gcenv").is_file());
    assert!(entries[0].join("provenance.gc").is_file());
    assert!(entries[0].join("workspace.toml").is_file());
    assert!(entries[0].join("genesis.lock").is_file());
    assert!(entries[0].join("profile.gc").is_file());
    assert!(entries[0].join("members.gc").is_file());
    assert!(entries[0].join("deps.gc").is_file());
    assert!(entries[0].join("caps-policy.toml").is_file());
    assert!(entries[0].join("wasi-http-bridge.gc").is_file());
    assert!(
        dir.join(".genesis")
            .join("runtime")
            .join("wasi-http-bridge")
            .join("http")
            .is_dir()
    );
    assert!(
        dir.join(".genesis")
            .join("runtime")
            .join("wasi-http-bridge")
            .join("https")
            .is_dir()
    );
}

#[test]
fn gcpm_env_hydrate_rejects_invalid_lock_before_store_or_environment_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ws",
            "--policy",
            "policy:default-v0.1",
        ])
        .assert()
        .success();

    let invalid_lock = r#"version = 2
workspace = "ws"
policy = "policy:default-v0.1"

[requirements]
dep = { selector = "snapshot:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", update_policy = 7 }

[locked]
"#;
    fs::write(dir.join("genesis.lock"), invalid_lock).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev", "--hydrate"])
        .assert()
        .failure();

    assert_eq!(
        fs::read_to_string(dir.join("genesis.lock")).unwrap(),
        invalid_lock
    );
    assert!(!dir.join(".genesis").join("store").exists());
    assert!(!dir.join(".genesis").join("env").exists());
}

#[test]
fn gcpm_env_rejects_nonregular_lock_before_store_or_environment_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "new",
            "--workspace",
            "ws",
            "--policy",
            "policy:default-v0.1",
        ])
        .assert()
        .success();

    fs::remove_file(dir.join("genesis.lock")).unwrap();
    fs::create_dir(dir.join("genesis.lock")).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev", "--hydrate"])
        .assert()
        .failure()
        .stdout(predicates::str::contains("not a regular file"));

    assert!(dir.join("genesis.lock").is_dir());
    assert!(!dir.join(".genesis").join("store").exists());
    assert!(!dir.join(".genesis").join("env").exists());
}

#[test]
fn gcpm_env_manifest_authority_rejects_duplicate_members_before_file_access() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"version = 1
workspace = "ws"

[[members]]
name = "duplicate"
path = "one"

[[members]]
name = "duplicate"
path = "two"

[profiles.dev]
caps_policy = "must-not-read.toml"
"#,
    )
    .unwrap();
    fs::write(
        dir.join("genesis.lock"),
        GenesisLock::empty("ws").to_toml_canonical(),
    )
    .unwrap();

    let output = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("core/pkg/bad-workspace-manifest"));
    assert!(output.contains("duplicate workspace member name"));
    assert!(!output.contains("must-not-read.toml"));
    assert!(!dir.join(".genesis").join("env").exists());
}

#[test]
fn gcpm_env_manifest_authority_rejects_nonregular_source_before_materialization() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.lock"),
        GenesisLock::empty("ws").to_toml_canonical(),
    )
    .unwrap();
    fs::create_dir(dir.join("workspace-dir")).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "env",
            "--profile",
            "dev",
            "--workspace-file",
            "workspace-dir",
        ])
        .assert()
        .failure()
        .stdout(predicates::str::contains("not a regular file"));

    assert!(dir.join("workspace-dir").is_dir());
    assert!(!dir.join(".genesis").join("env").exists());
}

#[test]
fn gcpm_run_manifest_authority_rejects_invalid_task_before_dispatch() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(
        dir.join("genesis.workspace.toml"),
        r#"version = 1
workspace = "ws"

[[members]]
name = "ws"
path = "."

[tasks.bad]
cmd = 7
file = "must-not-read.gc"
"#,
    )
    .unwrap();

    let output = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["run", "bad"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("core/pkg/bad-workspace-manifest"));
    assert!(output.contains("task cmd must be a non-empty string"));
    assert!(!output.contains("must-not-read.gc"));
}

#[test]
fn gcpm_env_identity_binds_capability_policy_bytes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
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
        .success();

    let first = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let first = parse_coreform_value_map(&first);
    let first_h = map_string(&first, ":env-h");
    let first_root = PathBuf::from(map_string(&first, ":env-root"));
    let first_root = if first_root.is_absolute() {
        first_root
    } else {
        dir.join(first_root)
    };

    fs::write(&caps, "allow = []\n# distinct admitted policy bytes\n").unwrap();
    let second = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let second = parse_coreform_value_map(&second);
    let second_h = map_string(&second, ":env-h");
    let second_root = PathBuf::from(map_string(&second, ":env-root"));
    let second_root = if second_root.is_absolute() {
        second_root
    } else {
        dir.join(second_root)
    };

    assert_ne!(first_h, second_h);
    assert_ne!(first_root, second_root);
    assert!(first_root.is_dir());
    assert!(second_root.is_dir());
    assert_eq!(
        fs::read(first_root.join("caps-policy.toml")).unwrap(),
        b"allow = []\n"
    );
    assert_eq!(
        fs::read(second_root.join("caps-policy.toml")).unwrap(),
        b"allow = []\n# distinct admitted policy bytes\n"
    );
}

#[test]
fn gcpm_env_corrupt_immutable_root_rejects_before_external_write() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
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
        .success();

    let first = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let first = parse_coreform_value_map(&first);
    let env_root = PathBuf::from(map_string(&first, ":env-root"));
    let env_root = if env_root.is_absolute() {
        env_root
    } else {
        dir.join(env_root)
    };
    let external_runtime = dir
        .join(".genesis")
        .join("runtime")
        .join("wasi-http-bridge")
        .join("runtime.gc");
    fs::write(env_root.join("env.gcenv"), b"corrupt\n").unwrap();
    fs::write(&external_runtime, b"sentinel\n").unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .failure()
        .stdout(predicates::str::contains(
            "immutable environment artifact differs",
        ));

    assert_eq!(fs::read(external_runtime).unwrap(), b"sentinel\n");
}

#[cfg(unix)]
#[test]
fn gcpm_env_symlinked_capability_policy_rejects_before_materialization() {
    use std::os::unix::fs::symlink;

    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);
    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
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
        .success();

    let real_caps = dir.join("caps.real.toml");
    fs::rename(&caps, &real_caps).unwrap();
    symlink(&real_caps, &caps).unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&real_caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .failure()
        .stdout(predicates::str::contains(
            "caps policy must be a regular non-symlink file",
        ));

    assert!(!dir.join(".genesis").join("env").exists());
    assert!(
        !dir.join(".genesis")
            .join("runtime")
            .join("wasi-http-bridge")
            .exists()
    );
}

#[test]
fn gcpm_env_hydrate_fetches_missing_locked_artifacts_via_store_get() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();

    let remote_dir = dir.join("remote-registry");
    fs::create_dir_all(&remote_dir).unwrap();
    let remote = format!("file://{}/", remote_dir.display());
    let remote_allow = format!("{remote}v1/");
    let caps = write_caps_with_store_remote(dir, &remote, &remote_allow);

    fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
    fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();

    cargo_bin_cmd!("genesis")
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
        .success();

    let snapshot = gc_coreform::parse_term("{:type :vcs/snapshot :v 1 :kind :package}").unwrap();
    let snapshot_bytes = gc_coreform::print_term(&snapshot).into_bytes();
    let snapshot_h = blake3::hash(&snapshot_bytes).to_hex().to_string();
    put_remote_artifact(&remote_dir, &snapshot_h, &snapshot_bytes);

    let commit = gc_coreform::parse_term(&format!(
        "{{:type :vcs/commit :v 1 :parents [] :base nil :patch nil :result \"{snapshot_h}\" :obligations [] :evidence []}}"
    ))
    .unwrap();
    let commit_bytes = gc_coreform::print_term(&commit).into_bytes();
    let commit_h = blake3::hash(&commit_bytes).to_hex().to_string();
    put_remote_artifact(&remote_dir, &commit_h, &commit_bytes);

    fs::write(
        dir.join("genesis.lock"),
        format!(
            r#"
version = 1
workspace = "ws"
policy = "policy:default-v0.1"

[requirements]
"dep" = {{ selector = "commit:{commit_h}", update_policy = "manual", registry = "default" }}

[locked]
"dep" = {{ commit = "{commit_h}", snapshot = "{snapshot_h}", registry = "default", source_selector = "commit:{commit_h}" }}
"#
        ),
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .code(10);

    let log = dir.join("env-hydrate.gclog");
    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["--log"])
        .arg(&log)
        .args(["env", "--profile", "dev", "--hydrate"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pkg-env-v0.1")
    );
    assert!(
        dir.join(".genesis")
            .join("store")
            .join(&snapshot_h)
            .is_file()
    );
    assert!(dir.join(".genesis").join("store").join(&commit_h).is_file());

    let log_src = fs::read_to_string(log).unwrap();
    assert!(log_src.contains("core/store::get"));
}
