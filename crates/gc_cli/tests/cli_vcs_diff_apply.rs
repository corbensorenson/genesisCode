use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;

fn write_caps(dir: &Path) -> PathBuf {
    let caps = dir.join("caps.toml");
    fs::write(
        &caps,
        r#"
allow = [
  "core/store::put",
  "core/store::get",
  "core/vcs-low::diff-terms",
  "core/vcs-low::apply-patch",
  "io/fs::read",
  "io/fs::write",
  "core/vcs-low::diff",
  "core/vcs-low::apply"
]

[store]
dir = "./.genesis/store"

[refs]
path = "./.genesis/refs.gc"

[op."core/vcs-low::diff"]
base_dir = "."
create_dirs = true

[op."core/vcs-low::apply"]
base_dir = "."
create_dirs = true

[op."io/fs::read"]
base_dir = "."

[op."io/fs::write"]
base_dir = "."
create_dirs = true
"#,
    )
    .unwrap();
    caps
}

fn store_put(dir: &Path, caps: &Path, term_src: &str, filename: &str) -> String {
    fs::write(dir.join(filename), term_src).unwrap();
    let out = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["store", "--caps"])
        .arg(caps)
        .args(["put", "--input"])
        .arg(filename)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).unwrap().trim().to_string()
}

#[test]
fn vcs_diff_then_apply_roundtrips_snapshot_bytes() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    let h1 = "1".repeat(64);
    let h2 = "2".repeat(64);
    let h3 = "3".repeat(64);

    let base_snap = format!(
        r#"
{{
  :type :vcs/snapshot
  :v 1
  :kind :contract
  :proto nil
  :overrides {{
    my/op::a "{h1}"
  }}
}}
"#
    );
    let to_snap = format!(
        r#"
{{
  :type :vcs/snapshot
  :v 1
  :kind :contract
  :proto nil
  :overrides {{
    my/op::a "{h2}"
    my/op::b "{h3}"
  }}
}}
"#
    );

    let base_h = store_put(dir, &caps, &base_snap, "base.gc");
    let to_h = store_put(dir, &caps, &to_snap, "to.gc");
    assert!(
        predicate::str::is_match("^[0-9a-f]{64}$")
            .unwrap()
            .eval(&base_h)
    );
    assert!(
        predicate::str::is_match("^[0-9a-f]{64}$")
            .unwrap()
            .eval(&to_h)
    );

    let patch_file = "delta.patch";
    let patch_path = dir.join(patch_file);
    let patch_h = String::from_utf8(
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["vcs", "--caps"])
            .arg(&caps)
            .args([
                "diff", "--base", &base_h, "--to", &to_h, "--out", patch_file,
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();
    assert!(
        predicate::str::is_match("^[0-9a-f]{64}$")
            .unwrap()
            .eval(&patch_h)
    );
    assert!(patch_path.exists());

    // patch file is canonical; storing it should yield the same patch hash.
    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["store", "--caps"])
        .arg(&caps)
        .args(["put", "--input"])
        .arg(&patch_path)
        .assert()
        .success()
        .stdout(format!("{patch_h}\n"));

    let snapshot_file = "out-snap.gc";
    let out_snap_path = dir.join(snapshot_file);
    let got_h = String::from_utf8(
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["vcs", "--caps"])
            .arg(&caps)
            .args([
                "apply",
                "--base",
                &base_h,
                "--patch",
                &patch_h,
                "--out",
                snapshot_file,
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();
    assert_eq!(got_h, to_h);
    let expected = cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["store", "--caps"])
        .arg(&caps)
        .args(["get", &to_h])
        .assert()
        .success();
    assert_eq!(
        fs::read(out_snap_path).unwrap(),
        expected.get_output().stdout.strip_suffix(b"\n").unwrap()
    );

    // Apply can also take a patch file path.
    let got2_h = String::from_utf8(
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["vcs", "--caps"])
            .arg(&caps)
            .args(["apply", "--base", &base_h, "--patch", patch_file])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();
    assert_eq!(got2_h, to_h);

    let protected_file = "protected.gc";
    let protected_path = dir.join(protected_file);
    let original = b"existing user content";
    fs::write(&protected_path, original).unwrap();
    for command in [
        ["diff", "--base", &base_h, "--to", &to_h],
        ["apply", "--base", &base_h, "--patch", &patch_h],
    ] {
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["vcs", "--caps"])
            .arg(&caps)
            .args(command)
            .arg("--out")
            .arg(&protected_path)
            .assert()
            .failure()
            .stderr(predicate::str::contains(
                "filesystem path must be base-relative",
            ));
        assert_eq!(fs::read(&protected_path).unwrap(), original);
    }

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["vcs", "--caps"])
        .arg(&caps)
        .args(["apply", "--base", &base_h, "--patch"])
        .arg(&patch_path)
        .args(["--out", protected_file])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "filesystem path must be base-relative",
        ));
    assert_eq!(fs::read(protected_path).unwrap(), original);
}

#[test]
fn vcs_apply_supports_patch_rename_op() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    let h1 = "a".repeat(64);
    let h2 = "b".repeat(64);

    let base_snap = format!(
        r#"
{{
  :type :vcs/snapshot
  :v 1
  :kind :contract
  :proto nil
  :overrides {{
    my/op::a "{h1}"
    my/op::b "{h2}"
  }}
}}
"#
    );
    let expect_snap = format!(
        r#"
{{
  :type :vcs/snapshot
  :v 1
  :kind :contract
  :proto nil
  :overrides {{
    my/op::b "{h2}"
    my/op::z "{h1}"
  }}
}}
"#
    );
    let patch_src = r#"
{
  :type :vcs/patch
  :v 1
  :ops [
    {:op :rename :from my/op::a :to my/op::z}
  ]
}
"#;

    let base_h = store_put(dir, &caps, &base_snap, "base.gc");
    let expect_h = store_put(dir, &caps, &expect_snap, "expect.gc");
    let patch_h = store_put(dir, &caps, patch_src, "rename.patch");

    let got_h = String::from_utf8(
        cargo_bin_cmd!("genesis")
            .current_dir(dir)
            .args(["vcs", "--caps"])
            .arg(&caps)
            .args(["apply", "--base", &base_h, "--patch", &patch_h])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
    .trim()
    .to_string();

    assert_eq!(got_h, expect_h);
}

#[test]
fn vcs_apply_rename_collision_fails() {
    let td = tempfile::tempdir().unwrap();
    let dir = td.path();
    let caps = write_caps(dir);

    let h1 = "c".repeat(64);
    let h2 = "d".repeat(64);

    let base_snap = format!(
        r#"
{{
  :type :vcs/snapshot
  :v 1
  :kind :contract
  :proto nil
  :overrides {{
    my/op::a "{h1}"
    my/op::b "{h2}"
  }}
}}
"#
    );
    let patch_src = r#"
{
  :type :vcs/patch
  :v 1
  :ops [
    {:op :rename :from my/op::a :to my/op::b}
  ]
}
"#;

    let base_h = store_put(dir, &caps, &base_snap, "base.gc");
    let patch_h = store_put(dir, &caps, patch_src, "rename-collision.patch");

    cargo_bin_cmd!("genesis")
        .current_dir(dir)
        .args(["vcs", "--caps"])
        .arg(&caps)
        .args(["apply", "--base", &base_h, "--patch", &patch_h])
        .assert()
        .failure()
        .stdout(predicate::str::contains("patch rename collision"));
}
