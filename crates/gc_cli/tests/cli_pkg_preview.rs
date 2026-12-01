use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::cargo::cargo_bin_cmd;
use gc_coreform::{Term, TermOrdKey, hash_term, parse_term};
use serde_json::Value;

mod support;

struct Fixture {
    _root: tempfile::TempDir,
    package: PathBuf,
    temp: PathBuf,
}

impl Fixture {
    fn new(source: &str, tests: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("project");
        let temp = root.path().join("scratch");
        fs::create_dir_all(package.join(".genesis/store")).unwrap();
        fs::create_dir(&temp).unwrap();
        fs::write(package.join(".genesis/store/prior"), b"existing evidence").unwrap();
        fs::write(package.join("caps.toml"), "allow = []\n").unwrap();
        fs::write(package.join("lib.gc"), source).unwrap();
        fs::write(package.join("package.toml"), format!(
            "# Keep this comment\nname='root'\nversion='1'\nobligations=['core/obligation::unit-tests']\nmodules=[{{path='lib.gc'}}]\ntests={tests:?}\n"
        )).unwrap();
        Self {
            _root: root,
            package,
            temp,
        }
    }

    fn run(&self, log: Option<&Path>, success: bool) -> Value {
        let before = inventory(&self.package);
        let mut cmd = cargo_bin_cmd!("genesis");
        cmd.current_dir(&self.package)
            .env("TMPDIR", &self.temp)
            .env("TMP", &self.temp)
            .env_remove("GENESIS_SELFHOST_COMPILED_CACHE_DISABLE")
            .env_remove("GENESIS_SELFHOST_COMPILED_CACHE_DIR")
            .args(["--json", "--selfhost-artifact"])
            .arg(support::repo_toolchain_artifact())
            .args(["gcpm", "--caps", "caps.toml"]);
        if let Some(log) = log {
            cmd.arg("--log").arg(log);
        }
        let output = cmd
            .args(["self-optimize", "--dry-run", "--caps", "caps.toml"])
            .output()
            .unwrap();
        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.success(), success, "{json}");
        assert_eq!(json["ok"], success, "{json}");
        assert_eq!(
            inventory(&self.package),
            before,
            "preview changed live package membership or bytes"
        );
        assert!(fs::read_dir(&self.temp).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("genesis-candidate-")
        }));
        json
    }
}

fn inventory(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut work = vec![root.to_path_buf()];
    let mut entries = BTreeMap::new();
    while let Some(dir) = work.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let path = e.path();
            let content = if e.file_type().unwrap().is_dir() {
                work.push(path.clone());
                None
            } else {
                Some(fs::read(&path).unwrap())
            };
            entries.insert(path.strip_prefix(root).unwrap().to_path_buf(), content);
        }
    }
    entries
}

fn evidence(json: &Value) -> PathBuf {
    let report = &json["data"]["report"];
    let store = PathBuf::from(report["preview_store"].as_str().unwrap());
    let log_source = fs::read_to_string(json["data"]["log"].as_str().unwrap()).unwrap();
    let log = gc_effects::EffectLog::from_term(&parse_term(&log_source).unwrap()).unwrap();
    let value = parse_term(json["data"]["value"].as_str().unwrap()).unwrap();
    assert_eq!(log.program_hash, hash_term(&value));
    let Term::Map(fields) = value else {
        panic!("expected map")
    };
    for name in [
        ":package-artifact",
        ":acceptance-artifact",
        ":translation-artifact",
        ":report-artifact",
    ] {
        if let Some(Term::Str(hash)) = fields.get(&TermOrdKey(Term::symbol(name))) {
            let bytes = fs::read(store.join(hash)).unwrap();
            assert_eq!(blake3::hash(&bytes).to_hex().as_str(), hash);
        }
    }
    store
}

#[test]
fn preview_preserves_shared_dependencies_and_publishes_readable_proofs() {
    let fx = Fixture::new(
        "(def ::meta '{:exports [root::x]})\n(def root::x (prim int/add 1 0))\n",
        &["root::tests"],
    );
    fs::write(
        fx.package.join("suite.gc"),
        "(def root::tests {\"x\" {:body (fn (_) (core/effect::pure root::x)) :expect 1}})\n",
    )
    .unwrap();
    for (dir, name, deps) in [
        ("deps/middle", "middle", "[{name='leaf',path='leaf'}]"),
        ("deps/middle/leaf", "leaf", "[]"),
    ] {
        let pkg = fx.package.join(dir);
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("package.toml"),format!("# retain\nname='{name}'\nversion='1'\nobligations=[]\nmodules=[{{path='lib.gc'}}]\ndependencies={deps}\n")).unwrap();
        fs::write(pkg.join("lib.gc"), format!("(def {name}::x 7)\n")).unwrap();
    }
    let manifest = fx.package.join("package.toml");
    let mut src = fs::read_to_string(&manifest).unwrap().replace(
        "modules=[{path='lib.gc'}]",
        "modules=[{path='lib.gc'},{path='suite.gc'}]",
    );
    src.push_str(
        "dependencies=[{name='middle',path='deps/middle'},{name='leaf',path='deps/middle/leaf'}]\n",
    );
    fs::write(manifest, src).unwrap();
    let log = fx.temp.join("requested.gclog");
    fs::hard_link(fx.package.join("lib.gc"), &log).unwrap();
    let j = fx.run(Some(&log), true);
    assert_eq!(j["data"]["report"]["proposed_count"], 1);
    assert_eq!(j["data"]["report"]["promoted"], false);
    assert_eq!(
        fs::canonicalize(j["data"]["log"].as_str().unwrap()).unwrap(),
        log.canonicalize().unwrap()
    );
    let store = evidence(&j);
    assert!(store.starts_with(fx.temp.canonicalize().unwrap()));
    let Term::Map(summary) = parse_term(j["data"]["value"].as_str().unwrap()).unwrap() else {
        panic!("expected preview summary")
    };
    let field = |key: &str| TermOrdKey(Term::symbol(key));
    let Term::Str(hash) = &summary[&field(":translation-artifact")] else {
        panic!("missing translation artifact")
    };
    let Term::Map(report) = parse_term(&fs::read_to_string(store.join(hash)).unwrap()).unwrap()
    else {
        panic!("expected translation report")
    };
    let Term::Vector(modules) = &report[&field(":modules")] else {
        panic!("missing translated modules")
    };
    let Term::Map(module) = &modules[0] else {
        panic!("expected translated module")
    };
    let Term::Vector(proposals) = &summary[&field(":proposed")] else {
        panic!("missing proposed modules")
    };
    let Term::Map(proposal) = &proposals[0] else {
        panic!("expected proposed module")
    };
    assert_eq!(module[&field(":changed")], Term::Bool(true));
    for (observation_key, proposal_key) in [(":orig-h", ":before-h"), (":opt-h", ":after-h")] {
        let Term::Bytes(observed) = &module[&field(observation_key)] else {
            panic!("expected module hash")
        };
        let hex: String = observed.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(proposal[&field(proposal_key)], Term::Str(hex));
    }
    let Term::Str(report_hash) = &summary[&field(":report-artifact")] else {
        panic!("missing preview report")
    };
    let Term::Map(preview) =
        parse_term(&fs::read_to_string(store.join(report_hash)).unwrap()).unwrap()
    else {
        panic!("expected preview report")
    };
    let read_evidence = |hash: &str| {
        let bytes = fs::read(store.join(hash)).unwrap();
        assert_eq!(blake3::hash(&bytes).to_hex().as_str(), hash);
        bytes
    };
    let descriptor = |name: &str| {
        let Term::Str(hash) = &preview[&field(name)] else {
            panic!("expected content address for {name}")
        };
        serde_json::from_slice::<Value>(&read_evidence(hash)).unwrap()
    };
    let original = descriptor(":original-snapshot-artifact");
    let candidate = descriptor(":candidate-snapshot-artifact");
    assert_ne!(original["snapshot"], candidate["snapshot"]);
    let retained_files = |snapshot: &Value| {
        snapshot["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                let bytes = read_evidence(entry["content"].as_str().unwrap());
                assert_eq!(entry["bytes"].as_u64().unwrap(), bytes.len() as u64);
                (entry["path"].as_str().unwrap().to_owned(), bytes)
            })
            .collect::<BTreeMap<_, _>>()
    };
    let original_files = retained_files(&original);
    let candidate_files = retained_files(&candidate);
    assert_eq!(
        original_files["lib.gc"],
        fs::read(fx.package.join("lib.gc")).unwrap()
    );
    assert_ne!(candidate_files["lib.gc"], original_files["lib.gc"]);
    assert_eq!(
        candidate_files["deps/middle/leaf/lib.gc"],
        original_files["deps/middle/leaf/lib.gc"]
    );
    let profile = descriptor(":execution-profile-artifact");
    assert_eq!(profile["host_observation"], "pure");
    assert_eq!(
        read_evidence(profile["caps_override"].as_str().unwrap()),
        b"allow = []\n"
    );
    assert_eq!(
        read_evidence(profile["frontend"]["artifact"].as_str().unwrap()),
        fs::read(support::repo_toolchain_artifact()).unwrap()
    );
    assert!(fs::read_dir(&store).unwrap().count() >= 6);
    assert!(
        Path::new(
            j["data"]["report"]["fix_options"][0]["path"]
                .as_str()
                .unwrap()
        )
        .is_file()
    );
}

#[test]
fn preview_requires_an_observation_of_the_proposed_change() {
    let rewrite = "(def root::x (prim int/add 1 0))";
    let cases = [
        (
            rewrite.to_string(),
            None,
            "matching, nonempty test observations",
        ),
        (
            format!(
                "{rewrite}\n(def root::tests {{\"x\" {{:body (fn (_) (core/effect::pure 1)) :expect 1}}}})\n"
            ),
            Some("root::tests"),
            "no test observation for definitions: root::x",
        ),
        (
            format!(
                "{rewrite}\n(def root::tests {{\"shadow\" {{:body (fn (_) (let ((root::x 9)) (core/effect::pure root::x))) :expect 9}}}})\n"
            ),
            Some("root::tests"),
            "no test observation for definitions: root::x",
        ),
    ];
    for (source, suite, expected_error) in cases {
        let suites: Vec<_> = suite.into_iter().collect();
        let fx = Fixture::new(&source, &suites);
        let result = fx.run(None, false);
        assert_eq!(result["data"]["report"]["proposed_count"], 1);
        assert_eq!(result["data"]["report"]["promotable"], false);
        assert!(
            result["data"]["value"]
                .as_str()
                .unwrap()
                .contains(expected_error),
            "{result}"
        );
    }
}

#[test]
fn preview_preserves_unchanged_and_invalid_packages_and_refuses_in_package_logs() {
    let fx = Fixture::new("17\n", &[]);
    fs::remove_dir_all(fx.package.join(".genesis")).unwrap();
    let j = fx.run(None, true);
    assert_eq!(j["data"]["report"]["proposed_count"], 0);
    assert_eq!(fs::read_dir(evidence(&j)).unwrap().count(), 0);
    let j = fx.run(Some(Path::new("lib.gc")), false);
    assert!(
        j["error"]["message"]
            .as_str()
            .unwrap()
            .contains("outside the package")
    );
    fs::write(fx.package.join("lib.gc"), "(").unwrap();
    let j = fx.run(None, false);
    assert_eq!(j["error"]["code"], "pkg/self-optimize");
}

#[test]
fn preview_refuses_host_requests_before_they_can_write() {
    let source = "(def root::x (prim int/add 1 0))\n(def root::tests {\"write\" {:body (fn (_) (core/effect::perform 'io/fs::write {:path \"witness\" :data \"changed\"} (fn (_) (core/effect::pure nil)))) :expect nil}})\n";
    let fx = Fixture::new(source, &["root::tests"]);
    let live = fx.package.canonicalize().unwrap();
    let base = serde_json::to_string(&live).unwrap();
    fs::write(
        fx.package.join("caps.toml"),
        format!("allow=['io/fs::write']\n[op.'io/fs::write']\nbase_dir={base}\n"),
    )
    .unwrap();
    let j = fx.run(None, false);
    assert!(
        j["data"]["value"]
            .as_str()
            .unwrap()
            .contains("isolated host observation"),
        "{j}"
    );
    assert!(evidence(&j).is_dir());
}
