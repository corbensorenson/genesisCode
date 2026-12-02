use assert_cmd::cargo::cargo_bin_cmd;
use tempfile::tempdir;

mod support;

#[cfg(feature = "parity-harness")]
fn build_selfhost_artifact(dir: &std::path::Path) -> std::path::PathBuf {
    support::copy_repo_toolchain_artifact(dir)
}

fn genesis_cmd() -> assert_cmd::Command {
    let mut cmd = cargo_bin_cmd!("genesis");
    cmd.env(
        "GENESIS_SELFHOST_TOOLCHAIN_ARTIFACT",
        support::repo_toolchain_artifact(),
    );
    cmd
}

#[test]
fn eval_stage1_pipeline_and_gate_match_baseline_for_pure_module() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    std::fs::write(
        &file,
        r#"
          (def x (prim int/add 1 (prim int/add 2 0)))
          x
        "#,
    )
    .unwrap();

    let base = genesis_cmd()
        .args(["eval", file.to_str().unwrap()])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let stage1 = genesis_cmd()
        .args([
            "eval",
            file.to_str().unwrap(),
            "--stage1-pipeline",
            "--stage1-gate",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let base_s = String::from_utf8(base).unwrap();
    let stage1_s = String::from_utf8(stage1).unwrap();
    assert_eq!(base_s.trim(), stage1_s.trim());
}

#[test]
fn eval_stage1_gate_fails_for_effect_program() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("effect.gc");
    std::fs::write(
        &file,
        r#"
          (core/effect::perform
            'sys/time::now
            nil
            (fn (t) (core/effect::pure t)))
        "#,
    )
    .unwrap();

    genesis_cmd()
        .args(["eval", file.to_str().unwrap(), "--stage1-gate"])
        .assert()
        .failure()
        .code(30);
}

#[test]
fn optimize_exhaustion_reports_the_side_and_preserves_outputs() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("original.gc");
    let wasm = dir.path().join("previous.wasm");
    let source = dir.path().join("candidate.gc");
    std::fs::write(&wasm, b"last accepted output").unwrap();
    // The large string is a user evaluation result. The input and frontend
    // bootstrap fit this memory limit before the gate evaluates either side.
    for (program, flag, limit, kind, dimension) in [
        (
            "(prim int/add 20 22)",
            "--step-limit",
            1,
            "step-limit",
            "steps",
        ),
        (
            r#"(prim str/len (prim str/repeat "x" 4194305))"#,
            "--max-string-len",
            4194304,
            "memory-limit",
            "string-len",
        ),
    ] {
        std::fs::write(&input, program).unwrap();
        let result = genesis_cmd()
            .args(["--json", flag, &limit.to_string(), "optimize"])
            .arg(&input)
            .arg("--emit-wasm")
            .arg(&wasm)
            .arg("--out")
            .arg(&source)
            .assert()
            .code(30);
        let json: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(json["error"]["code"], "obligation/stage1-validation");
        let exhausted = json["error"]["context"]["facts"]["resource_exhaustion"]
            .as_array()
            .unwrap();
        assert_eq!(
            exhausted[0],
            serde_json::json!({
                "side":"original","kind":kind,"dimension":dimension,"observed":limit+1,"limit":limit
            })
        );
        assert_eq!(std::fs::read(&wasm).unwrap(), b"last accepted output");
        assert!(!source.exists());
    }
}

#[test]
fn optimize_rejects_invalid_wasm_without_touching_either_output() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("invalid.gc");
    let existing = dir.path().join("previous.wasm");
    let absent = dir.path().join("candidate.gc");
    std::fs::write(&input, "(prim int/add 0 true)").unwrap();
    std::fs::write(&existing, b"last accepted output").unwrap();

    genesis_cmd()
        .arg("optimize")
        .arg(&input)
        .arg("--emit-wasm")
        .arg(&existing)
        .arg("--out")
        .arg(&absent)
        .assert()
        .code(30);
    assert_eq!(std::fs::read(existing).unwrap(), b"last accepted output");
    assert!(!absent.exists());
}

#[test]
fn optimized_source_preserves_branch_selection_and_arithmetic_failures() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("original.gc");
    let candidate = dir.path().join("optimized.gc");
    let observe = |path: &std::path::Path| {
        let result = genesis_cmd()
            .args(["--json", "eval"])
            .arg(path)
            .output()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        (
            result.status.code(),
            json["data"]["value"].clone(),
            json["error"].clone(),
        )
    };
    for (source, status, expected_value) in [
        (
            r#"(let ((flag false)) (if flag "left" "right"))"#,
            0,
            Some("\"right\""),
        ),
        (
            r#"(let ((flag true)) (let ((flag nil)) (if flag "left" "right")))"#,
            0,
            Some("\"right\""),
        ),
        ("(let ((flag true)) (if flag 7 missing))", 0, Some("7")),
        ("(if 'symbol 42 missing)", 0, Some("42")),
        ("(if unknown 8 9)", 20, None),
        ("(prim int/add 0 true)", 20, None),
        ("(prim int/mul 0 missing)", 20, None),
        ("(prim int/add z-error a-error)", 20, None),
    ] {
        std::fs::write(&input, source).unwrap();
        let baseline = observe(&input);
        assert_eq!(baseline.0, Some(status), "{source}");
        assert_eq!(baseline.1.as_str(), expected_value, "{source}");
        genesis_cmd()
            .arg("optimize")
            .arg(&input)
            .arg("--out")
            .arg(&candidate)
            .assert()
            .success();
        assert_eq!(observe(&candidate), baseline, "{source}");
    }
}

#[test]
fn optimize_emits_the_bytes_identified_by_translation_validation() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("string.gc");
    let wasm = dir.path().join("out.wasm");
    std::fs::write(&input, r#"(if false "other" "selected")"#).unwrap();
    let output = genesis_cmd()
        .args(["--json", "optimize"])
        .arg(input)
        .arg("--emit-wasm")
        .arg(&wasm)
        .assert()
        .success();
    let envelope: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let stage2 = &envelope["data"]["stage2"];
    let bytes = std::fs::read(wasm).unwrap();
    assert_eq!(stage2["ok"], true);
    assert_eq!(stage2["value_kind"], "str");
    assert_eq!(stage2["wasm_bytes_len"], bytes.len());
    assert_eq!(stage2["wasm_hash"], blake3::hash(&bytes).to_hex().as_str());
}

#[test]
fn optimize_admits_distinct_output_files_before_writing_either() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let source = root.join("input.gc");
    let wasm = root.join("result");
    std::fs::write(&source, "(prim int/add 40 2)").unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    let optimize = |wasm: &std::path::Path, core: &std::path::Path| {
        let mut cmd = genesis_cmd();
        cmd.args(["--json", "optimize"])
            .arg(&source)
            .arg("--emit-wasm")
            .arg(wasm)
            .arg("--out")
            .arg(core);
        cmd
    };
    let refuse = |a: &std::path::Path, b: &std::path::Path| {
        let output = optimize(a, b).assert().code(70);
        let json: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert_eq!(json["error"]["code"], "io/write");
        assert!(
            json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("distinct")
        );
    };
    refuse(&wasm, &wasm);
    refuse(&wasm, &root.join("sub/../result"));
    assert!(!wasm.exists());
    std::fs::write(&wasm, b"previous accepted output").unwrap();
    let hard = root.join("hard-link");
    std::fs::hard_link(&wasm, &hard).unwrap();
    refuse(&wasm, &hard);
    assert_eq!(std::fs::read(&hard).unwrap(), b"previous accepted output");

    #[cfg(unix)]
    {
        let link = root.join("soft-link");
        let target = root.join("new-target");
        std::os::unix::fs::symlink("new-target", &link).unwrap();
        refuse(&link, &target);
        refuse(&target, &link);
        assert!(link.is_symlink());
        assert!(!target.exists());
        std::fs::write(&target, b"prior target").unwrap();
        refuse(&target, &link);
        assert_eq!(std::fs::read(&target).unwrap(), b"prior target");
    }

    let absent = root.join("absent");
    optimize(&absent, &root.join("missing-parent/out"))
        .assert()
        .code(70);
    assert!(!absent.exists());
    optimize(&wasm, &root.join("missing-parent/out"))
        .assert()
        .code(70);
    assert_eq!(std::fs::read(&wasm).unwrap(), b"previous accepted output");
    // Let the host determine whether case variants are distinct entries.
    let lower = root.join("case-probe");
    let upper = root.join("CASE-PROBE");
    std::fs::write(&lower, b"case probe").unwrap();
    let same_spelling = upper.exists();
    std::fs::remove_file(&lower).unwrap();
    if same_spelling {
        refuse(&lower, &upper);
        assert!(!lower.exists());
    } else {
        optimize(&lower, &upper).assert().success();
        assert!(std::fs::read(&lower).unwrap().starts_with(b"\0asm"));
        assert_eq!(std::fs::read(&upper).unwrap(), b"42\n");
    }
    let core = root.join("result.gc");
    std::fs::write(&core, b"a longer previous source").unwrap();
    let output = optimize(&wasm, &core).assert().success();
    let json: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let bytes = std::fs::read(&wasm).unwrap();
    assert_eq!(
        json["data"]["stage2"]["wasm_hash"],
        blake3::hash(&bytes).to_hex().as_str()
    );
    assert_eq!(std::fs::read(&core).unwrap(), b"42\n");
}

#[test]
fn optimize_stage1_gate_fails_for_effect_program() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("effect.gc");
    std::fs::write(
        &file,
        r#"
          (core/effect::perform
            'sys/time::now
            nil
            (fn (t) (core/effect::pure t)))
        "#,
    )
    .unwrap();

    genesis_cmd()
        .args(["optimize", file.to_str().unwrap(), "--stage1-gate"])
        .assert()
        .failure()
        .code(30);
}

#[cfg(feature = "parity-harness")]
#[test]
fn optimize_selfhost_engine_matches_rust_stage1_output() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    let artifact = build_selfhost_artifact(dir.path());
    std::fs::write(
        &file,
        r#"
          (def x (prim int/add 0 (prim int/add 1 2)))
          x
        "#,
    )
    .unwrap();

    let rust = cargo_bin_cmd!("genesis_parity")
        .args(["optimize", file.to_str().unwrap(), "--engine", "rust"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let selfhost = genesis_cmd()
        .args([
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "optimize",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let rust_s = String::from_utf8(rust).unwrap();
    let selfhost_s = String::from_utf8(selfhost).unwrap();
    assert_eq!(rust_s, selfhost_s);
}

#[cfg(feature = "parity-harness")]
#[test]
fn eval_selfhost_engine_stage1_gate_matches_rust() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("m.gc");
    let artifact = build_selfhost_artifact(dir.path());
    std::fs::write(
        &file,
        r#"
          (def x (prim int/add 4 (prim int/add 5 0)))
          x
        "#,
    )
    .unwrap();

    let rust = cargo_bin_cmd!("genesis_parity")
        .args([
            "eval",
            file.to_str().unwrap(),
            "--engine",
            "rust",
            "--stage1-gate",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let selfhost = genesis_cmd()
        .args([
            "--selfhost-artifact",
            artifact.to_str().unwrap(),
            "eval",
            file.to_str().unwrap(),
            "--engine",
            "selfhost",
            "--stage1-gate",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let rust_s = String::from_utf8(rust).unwrap();
    let selfhost_s = String::from_utf8(selfhost).unwrap();
    assert_eq!(rust_s.trim(), selfhost_s.trim());
}
