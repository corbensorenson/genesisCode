#[test]
fn gcpm_env_runtime_backend_profile_contract_is_machine_readable() {
    let td = tempfile::tempdir().unwrap();
    let mut workspace = WorkspaceConfig::empty("ws");
    workspace.defaults.registry = Some("gen://registry".to_string());
    workspace.defaults.runtime_backend = Some("headless".to_string());
    for (name, caps_policy) in [
        ("ci", "caps.ci.toml"),
        ("dev", "caps.toml"),
        ("release", "caps.release.toml"),
    ] {
        workspace.profiles.insert(
            name.to_string(),
            gc_pkg::WorkspaceProfile {
                caps_policy: Some(caps_policy.to_string()),
                registry: workspace.defaults.registry.clone(),
                policy: workspace.defaults.policy.clone(),
                toolchain: None,
                runtime_backend: workspace.defaults.runtime_backend.clone(),
            },
        );
    }
    let workspace = workspace.to_toml_canonical();
    let mut lock = GenesisLock::empty("ws");
    lock.registries
        .insert("default".to_string(), "gen://registry".to_string());
    let lock = lock.to_toml_canonical();
    let expected_active = if cfg!(feature = "profile-backend") {
        "backend"
    } else if cfg!(feature = "profile-gpu") {
        "gpu"
    } else if cfg!(feature = "profile-gfx") {
        "gfx"
    } else {
        "headless"
    };

    let cache_var = "GENESIS_SELFHOST_COMPILED_CACHE_DIR";
    let cache = std::env::var_os(cache_var)
        .map(|path| td.path().join(path))
        .unwrap_or_else(|| td.path().join("compiled-cache"));
    let probe = |backend: Option<&str>| {
        // Each command may materialize an environment. Give it the same input
        // bytes in a private workspace and share only the compiled toolchain.
        let fixture = tempfile::tempdir_in(td.path()).unwrap();
        let dir = fixture.path();
        let caps = write_caps(dir);
        fs::write(dir.join("caps.ci.toml"), "allow = []\n").unwrap();
        fs::write(dir.join("caps.release.toml"), "allow = []\n").unwrap();
        fs::write(dir.join("genesis.workspace.toml"), &workspace).unwrap();
        fs::write(dir.join("genesis.lock"), &lock).unwrap();
        let mut cli = cargo_bin_cmd!("genesis");
        cli.current_dir(dir)
            .env(cache_var, &cache)
            .args(["--json", "gcpm", "--caps"])
            .arg(caps)
            .args(["env", "--profile", "dev"]);
        if let Some(backend) = backend {
            cli.args(["--runtime-backend", backend]);
        }
        cli.assert()
    };
    let (default, overridden, incompatible) = std::thread::scope(|scope| {
        let default = scope.spawn(|| probe(None));
        let overridden = scope.spawn(|| probe(Some("profile-headless")));
        let incompatible =
            (expected_active != "backend").then(|| scope.spawn(|| probe(Some("backend"))));
        (
            default.join().unwrap(),
            overridden.join().unwrap(),
            incompatible.map(|child| child.join().unwrap()),
        )
    });

    let out_default = default.success();
    let map_default = parse_coreform_value_map(&out_default.get_output().stdout);
    assert_eq!(
        map_string(&map_default, ":active-runtime-backend-profile"),
        expected_active
    );
    assert_eq!(
        map_string(&map_default, ":runtime-backend-profile"),
        "headless"
    );
    assert_eq!(
        map_default.get(&TermOrdKey(Term::symbol(":runtime-backend-compatible"))),
        Some(&Term::Bool(true))
    );

    let out_override = overridden.success();
    let map_override = parse_coreform_value_map(&out_override.get_output().stdout);
    assert_eq!(
        map_override.get(&TermOrdKey(Term::symbol(":runtime-backend-profile"))),
        Some(&Term::Str("headless".to_string()))
    );
    assert_eq!(
        map_override.get(&TermOrdKey(Term::symbol(":runtime-backend-compatible"))),
        Some(&Term::Bool(true))
    );

    if let Some(incompatible) = incompatible {
        incompatible.code(10).stdout(predicates::str::contains(
            "incompatible with active runtime backend",
        ));
    }
}

#[test]
fn gcpm_env_selection_override_masks_invalid_lower_precedence_values() {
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
role = "root"

[defaults]
runtime_backend = "invalid-default"

[profiles."dev"]
caps_policy = "caps.toml"
runtime_backend = "invalid-profile"
"#,
    )
    .unwrap();
    fs::write(
        dir.join("genesis.lock"),
        "version = 2\nworkspace = \"ws\"\npolicy = \"policy:default-v0.1\"\n\n[requirements]\n\n[locked]\n\n",
    )
    .unwrap();

    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "env",
            "--profile",
            "dev",
            "--runtime-backend",
            "  PROFILE-HEADLESS  ",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let map = parse_coreform_value_map(&out);
    assert_eq!(
        map.get(&TermOrdKey(Term::symbol(":runtime-backend-profile"))),
        Some(&Term::Str("headless".to_string()))
    );
    assert_eq!(
        map.get(&TermOrdKey(Term::symbol(":runtime-backend-compatible"))),
        Some(&Term::Bool(true))
    );
}

#[test]
fn gcpm_env_selection_invalid_selected_backend_rejects_before_materialization() {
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
role = "root"

[profiles."dev"]
caps_policy = "caps.toml"
runtime_backend = "invalid-profile"
"#,
    )
    .unwrap();
    fs::write(
        dir.join("genesis.lock"),
        "version = 2\nworkspace = \"ws\"\npolicy = \"policy:default-v0.1\"\n\n[requirements]\n\n[locked]\n\n",
    )
    .unwrap();

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args(["env", "--profile", "dev"])
        .assert()
        .failure()
        .stdout(predicates::str::contains(
            "core/pkg/bad-workspace-env-selection",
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
fn gcpm_env_backend_profile_materializes_effective_caps_with_bridge_digest() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "scaffold",
            "--archetype",
            "service",
            "--name",
            "backend-demo",
            "--root",
            "app",
        ])
        .assert()
        .success();

    let app_dir = dir.join("app");
    let out = cargo_bin_cmd!("genesis")
        .current_dir(&app_dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(app_dir.join("caps.toml"))
        .args([
            "env",
            "--profile",
            "backend",
            "--runtime-backend",
            "profile-headless",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let map = parse_coreform_value_map(&out);
    assert_eq!(
        map.get(&TermOrdKey(Term::symbol(":backend-bridge-ready"))),
        Some(&Term::Bool(true))
    );
    let effective_caps = map_string(&map, ":caps-policy-effective");
    assert!(effective_caps.ends_with("caps-policy.backend.effective.toml"));
    let bridge_cmd = map_string(&map, ":backend-bridge-cmd");
    let bridge_cmd_path = PathBuf::from(&bridge_cmd);
    assert!(
        bridge_cmd_path.is_file(),
        "bridge cmd must exist: {bridge_cmd}"
    );
    let bridge_cmd_name = bridge_cmd_path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    assert!(
        bridge_cmd.ends_with(".genesis/runtime/backend/host_bridge")
            || bridge_cmd.ends_with(".genesis/runtime/backend/host_bridge.exe")
            || bridge_cmd.ends_with(".genesis/runtime/backend/host_bridge.sh")
            || bridge_cmd.ends_with(".genesis/runtime/backend/host_bridge.cmd")
            || bridge_cmd_name.starts_with("genesis"),
        "unexpected backend bridge cmd path: {bridge_cmd}"
    );
    let bridge_sha = map_string(&map, ":backend-bridge-sha256");
    assert!(bridge_sha.starts_with("sha256:"));

    let env_root = map_string(&map, ":env-root");
    let effective_caps_src = fs::read_to_string(
        if PathBuf::from(&env_root).is_absolute() {
            PathBuf::from(env_root)
        } else {
            app_dir.join(env_root)
        }
        .join("caps-policy.backend.effective.toml"),
    )
    .unwrap();
    assert!(effective_caps_src.contains("allow_programs = [\"*\"]"));
    assert!(effective_caps_src.contains("bridge_cmd_sha256 = \"sha256:"));
}

#[test]
fn gcpm_env_backend_profile_bridge_runs_host_family_smoke_without_manual_bridge_setup() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "scaffold",
            "--archetype",
            "service",
            "--name",
            "backend-smoke",
            "--root",
            "app",
        ])
        .assert()
        .success();

    let app_dir = dir.join("app");
    let out = cargo_bin_cmd!("genesis")
        .current_dir(&app_dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(app_dir.join("caps.toml"))
        .args([
            "env",
            "--profile",
            "backend",
            "--runtime-backend",
            "profile-headless",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let map = parse_coreform_value_map(&out);
    assert_eq!(
        map.get(&TermOrdKey(Term::symbol(":backend-bridge-ready"))),
        Some(&Term::Bool(true))
    );
    let effective_caps = map_string(&map, ":caps-policy-effective");

    cargo_bin_cmd!("genesis")
        .current_dir(&app_dir)
        .args(["keygen", "--out", ".genesis/keys/mirror-key.toml"])
        .assert()
        .success();

    let file_name = "backend_bridge_host_families.gc";
    let log_name = "backend_bridge_host_families.gclog";
    fs::write(
        app_dir.join(file_name),
        r#"
(def prog
  ((core/effect::bind (core/effect::perform 'io/net::dns-resolve {:name "localhost"} (fn (x) (core/effect::pure x))))
    (fn (dns)
      ((core/effect::bind (core/effect::perform 'io/db::connect {:target "sqlite://data/backend_smoke.db"} (fn (x) (core/effect::pure x))))
        (fn (db)
          ((core/effect::bind (core/effect::perform 'sys/process::exec {:program "echo" :args ["bridge-ok"] :env {}} (fn (x) (core/effect::pure x))))
            (fn (process)
              ((core/effect::bind (core/effect::perform 'core/crypto::hash {:algorithm "sha256" :data "abc"} (fn (x) (core/effect::pure x))))
                (fn (digest)
                  ((core/effect::bind (core/effect::perform 'core/crypto::sign {:algorithm "ed25519" :key-id "mirror-key" :message "abc"} (fn (x) (core/effect::pure x))))
                    (fn (signature)
                      ((core/effect::bind (core/effect::perform 'core/crypto::kdf {:algorithm "hkdf-sha256" :key-id "mirror-key" :info "ctx" :length 32 :salt "s"} (fn (x) (core/effect::pure x))))
                        (fn (kdf)
                          ((core/effect::bind (core/effect::perform 'core/crypto::aead-seal {:algorithm "aes-256-gcm" :key-id "mirror-key" :plaintext "abc" :aad "a" :nonce b"0123456789ab"} (fn (x) (core/effect::pure x))))
                            (fn (aead)
                              ((core/effect::bind (core/effect::perform 'host/plugin::command {:plugin "demo" :command "run" :payload {:ok true}} (fn (x) (core/effect::pure x))))
                                (fn (plugin)
                                  ((core/effect::bind (core/effect::perform 'host/ffi::buffer-pin {:abi-id "genesis/ffi.memory.v1" :bytes "abc"} (fn (x) (core/effect::pure x))))
                                    (fn (ffi)
                                      (core/effect::pure
                                        {:dns dns :db db :process process :digest digest
                                         :signature signature :kdf kdf :aead aead
                                         :plugin plugin :ffi ffi}))))))))))))))))))))
prog
"#,
    )
    .unwrap();

    let run_out = cargo_bin_cmd!("genesis")
        .current_dir(&app_dir)
        .args([
            "run",
            file_name,
            "--caps",
            &effective_caps,
            "--log",
            log_name,
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let run_src = String::from_utf8(run_out).unwrap();
    for expected_marker in [
        ":addrs",
        ":connection-id",
        ":stdout",
        ":digest",
        ":signature",
        ":key",
        ":tag",
        ":plugin",
        ":handle",
    ] {
        assert!(
            run_src.contains(expected_marker),
            "missing expected marker `{expected_marker}`: {run_src}"
        );
    }
    assert_eq!(
        run_src
            .matches(":backend \"first-party-backend-bridge\"")
            .count(),
        9,
        "every host-family response must bind the backend: {run_src}"
    );

    cargo_bin_cmd!("genesis")
        .current_dir(&app_dir)
        .args(["replay", file_name, "--log", log_name])
        .assert()
        .success();
}
