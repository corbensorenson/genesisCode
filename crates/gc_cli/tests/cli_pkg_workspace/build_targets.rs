#[test]
fn gcpm_build_target_is_reproducible_and_emits_provenance_bundle() {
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
        .args(["pack", "--pkg", "package.toml"])
        .assert()
        .success();

    let out_a = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "build",
            "--pkg",
            "package.toml",
            "--target",
            "web",
            "--out-dir",
            ".genesis/build-targets",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json_a: serde_json::Value = serde_json::from_slice(&out_a).unwrap();
    assert_eq!(
        json_a.get("kind").and_then(|x| x.as_str()),
        Some("genesis/pkg-build-v0.1")
    );
    let map_a = parse_coreform_value_map(&out_a);
    let bundle_root_raw = map_string(&map_a, ":bundle-root");
    let bundle_root_rel = PathBuf::from(&bundle_root_raw);
    let bundle_root = if bundle_root_rel.is_absolute() {
        bundle_root_rel
    } else {
        dir.join(bundle_root_rel)
    };
    let bundle_h = map_string(&map_a, ":bundle-h");
    assert_eq!(map_string(&map_a, ":target"), "web".to_string());
    assert!(bundle_root.join("build_manifest.gc").is_file());
    assert!(bundle_root.join("provenance.gc").is_file());
    assert!(bundle_root.join("package.toml").is_file());
    assert!(bundle_root.join("package_artifact.txt").is_file());
    let manifest_before = fs::read_to_string(bundle_root.join("build_manifest.gc")).unwrap();
    let provenance_before = fs::read_to_string(bundle_root.join("provenance.gc")).unwrap();

    let out_b = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["--json", "gcpm", "--caps"])
        .arg(&caps)
        .args([
            "build",
            "--pkg",
            "package.toml",
            "--target",
            "web",
            "--out-dir",
            ".genesis/build-targets",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let map_b = parse_coreform_value_map(&out_b);
    assert_eq!(map_string(&map_b, ":bundle-h"), bundle_h);
    assert_eq!(map_string(&map_b, ":bundle-root"), bundle_root_raw);

    let manifest_after = fs::read_to_string(bundle_root.join("build_manifest.gc")).unwrap();
    let provenance_after = fs::read_to_string(bundle_root.join("provenance.gc")).unwrap();
    assert_eq!(manifest_before, manifest_after);
    assert_eq!(provenance_before, provenance_after);

    let manifest_t = gc_coreform::parse_term(&manifest_before).unwrap();
    let Term::Map(manifest_m) = manifest_t else {
        panic!("build manifest must be map");
    };
    assert_eq!(
        manifest_m.get(&TermOrdKey(Term::symbol(":type"))),
        Some(&Term::symbol(":gcpm/build-manifest"))
    );
    assert_eq!(
        manifest_m.get(&TermOrdKey(Term::symbol(":target"))),
        Some(&Term::Str("web".to_string()))
    );

    let provenance_t = gc_coreform::parse_term(&provenance_before).unwrap();
    let Term::Map(provenance_m) = provenance_t else {
        panic!("provenance must be map");
    };
    assert_eq!(
        provenance_m.get(&TermOrdKey(Term::symbol(":type"))),
        Some(&Term::symbol(":gcpm/build-provenance"))
    );
    assert_eq!(
        provenance_m.get(&TermOrdKey(Term::symbol(":bundle-h"))),
        Some(&Term::Str(bundle_h))
    );
    for (key, expected) in [
        (":artifact-path", "artifact/package.webbundle"),
        (":signature-path", "artifact/package.webbundle.sig"),
        (":executable-path", "artifact/launch_web.gc"),
        (":entrypoint-path", "artifact/entrypoint.gc"),
        (":launcher-path", "artifact/launch_web.sh"),
    ] {
        assert_eq!(
            map_string(&provenance_m, key),
            expected,
            "provenance path {key} must be bundle-relative"
        );
    }
}

#[test]
fn gcpm_build_supports_mobile_and_edge_target_contracts() {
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
        .args(["pack", "--pkg", "package.toml"])
        .assert()
        .success();

    let targets = [
        (
            "ios",
            "native",
            "mobile-ios",
            "ios-app-bundle-v1",
            "ios-ipa-zip-v1",
        ),
        (
            "android",
            "native",
            "mobile-android",
            "android-app-bundle-v1",
            "android-aab-zip-v1",
        ),
        (
            "edge",
            "wasm32-wasi-preview2",
            "edge-runtime",
            "edge-wasi-bundle-v1",
            "edge-wasm-module-v1",
        ),
        (
            "service-runtime",
            "wasm32-wasi-preview2",
            "service-runtime",
            "service-runtime-bundle-v1",
            "service-runtime-wasm-module-v1",
        ),
    ];

    for (
        target,
        expected_runtime,
        expected_host,
        expected_artifact_format,
        expected_payload_kind,
    ) in targets
    {
        let out = cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["--json", "gcpm", "--caps"])
            .arg(&caps)
            .args([
                "build",
                "--pkg",
                "package.toml",
                "--target",
                target,
                "--out-dir",
                ".genesis/build-targets-ext",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let map = parse_coreform_value_map(&out);
        assert_eq!(map_string(&map, ":target"), target);
        let bundle_root_raw = map_string(&map, ":bundle-root");
        let bundle_root_rel = PathBuf::from(&bundle_root_raw);
        let bundle_root = if bundle_root_rel.is_absolute() {
            bundle_root_rel
        } else {
            dir.join(bundle_root_rel)
        };
        let build_manifest_src =
            fs::read_to_string(bundle_root.join("build_manifest.gc")).expect("read build_manifest");
        let build_manifest =
            gc_coreform::parse_term(&build_manifest_src).expect("parse build_manifest");
        let Term::Map(build_manifest_map) = build_manifest else {
            panic!("build_manifest must be map");
        };
        assert_eq!(
            map_string(&build_manifest_map, ":pipeline-kind"),
            "executable-target-bundle-v2"
        );
        let profile = map_map(&build_manifest_map, ":target-profile");
        assert_eq!(
            map_string(profile, ":runtime"),
            expected_runtime,
            "target {target} runtime mismatch"
        );
        assert_eq!(
            map_string(profile, ":host-profile"),
            expected_host,
            "target {target} host-profile mismatch"
        );
        assert_eq!(
            map_string(profile, ":artifact-format"),
            expected_artifact_format,
            "target {target} artifact-format mismatch"
        );

        let (package_rel, signature_rel, launch_rel, launcher_rel) = match target {
            "web" => (
                "artifact/package.webbundle",
                "artifact/package.webbundle.sig",
                "artifact/launch_web.gc",
                "artifact/launch_web.sh",
            ),
            "desktop" => (
                "artifact/package.desktop.app",
                "artifact/package.desktop.app.sig",
                "artifact/launch_desktop.gc",
                "artifact/launch_desktop.sh",
            ),
            "service" => (
                "artifact/package.service.bin",
                "artifact/package.service.bin.sig",
                "artifact/launch_service.gc",
                "artifact/launch_service.sh",
            ),
            "ios" => (
                "artifact/package.ipa",
                "artifact/package.ipa.sig",
                "artifact/launch_ios.gc",
                "artifact/launch_ios.sh",
            ),
            "android" => (
                "artifact/package.aab",
                "artifact/package.aab.sig",
                "artifact/launch_android.gc",
                "artifact/launch_android.sh",
            ),
            "edge" => (
                "artifact/package.edge.wasm",
                "artifact/package.edge.wasm.sig",
                "artifact/launch_edge.gc",
                "artifact/launch_edge.sh",
            ),
            "service-runtime" => (
                "artifact/package.service-runtime.wasm",
                "artifact/package.service-runtime.wasm.sig",
                "artifact/launch_service_runtime.gc",
                "artifact/launch_service_runtime.sh",
            ),
            other => panic!("unexpected target {other}"),
        };
        let package_path = bundle_root.join(package_rel);
        let signature_path = bundle_root.join(signature_rel);
        let launch_adapter = bundle_root.join(launch_rel);
        let launch_script = bundle_root.join(launcher_rel);
        let entrypoint_path = bundle_root.join("artifact/entrypoint.gc");
        assert!(
            package_path.is_file(),
            "target {target} missing package artifact"
        );
        assert!(
            signature_path.is_file(),
            "target {target} missing package signature"
        );
        assert!(
            launch_adapter.is_file(),
            "target {target} missing launch adapter"
        );
        assert!(
            launch_script.is_file(),
            "target {target} missing launch script"
        );
        assert!(
            entrypoint_path.is_file(),
            "target {target} missing bundled entrypoint"
        );
        let provenance_src =
            fs::read_to_string(bundle_root.join("provenance.gc")).expect("read target provenance");
        let provenance_term =
            gc_coreform::parse_term(&provenance_src).expect("parse target provenance");
        let Term::Map(provenance_map) = provenance_term else {
            panic!("target {target} provenance must be map");
        };
        for (key, expected) in [
            (":artifact-path", package_rel),
            (":signature-path", signature_rel),
            (":executable-path", launch_rel),
            (":entrypoint-path", "artifact/entrypoint.gc"),
            (":launcher-path", launcher_rel),
        ] {
            assert_eq!(
                map_string(&provenance_map, key),
                expected,
                "target {target} provenance path {key} must be bundle-relative"
            );
        }
        let package_bytes = fs::read(&package_path).expect("read package bytes");
        match target {
            "ios" => {
                assert!(
                    is_zip_bytes(&package_bytes),
                    "ios package must be a zip archive"
                );
                assert!(
                    package_bytes
                        .windows("Payload/Genesis.app/Info.plist".len())
                        .any(|w| w == b"Payload/Genesis.app/Info.plist"),
                    "ios package missing Info.plist entry"
                );
            }
            "android" => {
                assert!(
                    is_zip_bytes(&package_bytes),
                    "android package must be a zip archive"
                );
                assert!(
                    package_bytes
                        .windows("base/manifest/AndroidManifest.xml".len())
                        .any(|w| w == b"base/manifest/AndroidManifest.xml"),
                    "android package missing AndroidManifest entry"
                );
            }
            "edge" | "service-runtime" => {
                assert!(
                    is_wasm_bytes(&package_bytes),
                    "target {target} package must be wasm"
                );
            }
            _ => {}
        }

        let launch_src = fs::read_to_string(&launch_adapter).unwrap();
        let launch_term = gc_coreform::parse_term(&launch_src).expect("parse launch adapter");
        let Term::Map(launch_map) = launch_term else {
            panic!("target {target} launch adapter must be map");
        };
        assert_eq!(
            launch_map.get(&TermOrdKey(Term::symbol(":type"))),
            Some(&Term::symbol(":gcpm/target-exec-adapter"))
        );
        assert_eq!(
            launch_map.get(&TermOrdKey(Term::symbol(":target"))),
            Some(&Term::Str(target.to_string()))
        );
        assert_eq!(
            launch_map.get(&TermOrdKey(Term::symbol(":payload-kind"))),
            Some(&Term::Str(expected_payload_kind.to_string()))
        );
        let launch_verify = map_map(&launch_map, ":verify");
        let launch_sha256 = map_map(launch_verify, ":sha256");
        assert_eq!(
            map_string(launch_sha256, ":package"),
            PathBuf::from(package_rel)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        );
        assert_eq!(
            map_string(launch_sha256, ":signature"),
            PathBuf::from(signature_rel)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        );
        let launch_entrypoint = map_map(&launch_map, ":entrypoint");
        assert_eq!(map_string(launch_entrypoint, ":path"), "entrypoint.gc");

        let bundle_h = map_string(&map, ":bundle-h");
        let boot_out = Command::new("bash")
            .arg(&launch_script)
            .arg("--boot")
            .output()
            .expect("run boot lane");
        assert!(
            boot_out.status.success(),
            "target {target} boot lane failed: {:?}",
            boot_out
        );
        let boot_prefix = format!("boot-exec-ok:{target}:{bundle_h}:");
        let boot_msg = String::from_utf8(boot_out.stdout)
            .unwrap()
            .trim()
            .to_string();
        assert!(
            boot_msg.starts_with(&boot_prefix),
            "target {target} boot lane output mismatch: {boot_msg}"
        );
        assert!(
            is_hex_64(&boot_msg[boot_prefix.len()..]),
            "target {target} boot lane digest must be hex64: {boot_msg}"
        );

        let smoke_out_a = Command::new("bash")
            .arg(&launch_script)
            .arg("--smoke")
            .output()
            .expect("run smoke lane a");
        assert!(
            smoke_out_a.status.success(),
            "target {target} smoke lane a failed: {:?}",
            smoke_out_a
        );
        let smoke_out_b = Command::new("bash")
            .arg(&launch_script)
            .arg("--smoke")
            .output()
            .expect("run smoke lane b");
        assert!(
            smoke_out_b.status.success(),
            "target {target} smoke lane b failed: {:?}",
            smoke_out_b
        );
        let smoke_trimmed_a = String::from_utf8(smoke_out_a.stdout)
            .unwrap()
            .trim()
            .to_string();
        let smoke_trimmed_b = String::from_utf8(smoke_out_b.stdout)
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            smoke_trimmed_a, smoke_trimmed_b,
            "target {target} smoke lane must be deterministic"
        );
        let smoke_prefix = format!("smoke-exec-ok:{target}:{bundle_h}:");
        let smoke_msg = smoke_trimmed_a;
        assert!(
            smoke_msg.starts_with(&smoke_prefix),
            "target {target} smoke lane output mismatch: {smoke_msg}"
        );
        assert!(
            is_hex_64(&smoke_msg[smoke_prefix.len()..]),
            "target {target} smoke lane digest must be hex64: {smoke_msg}"
        );
    }
}
