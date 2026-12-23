//! CLI behavior tests: exit codes, formats, and subcommands.
//!
//! Exit-code contract: 0 = clean, 1 = violations, 2 = config/analysis error.

use std::path::{Path, PathBuf};
use std::process::Command;

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cargo-architecture"))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn run(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(binary())
        .args(args)
        .output()
        .expect("CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn check(name: &str, extra: &[&str]) -> (i32, String, String) {
    let root = fixture(name);
    let manifest = root.join("Cargo.toml");
    let contract = root.join("architecture.contract.json");
    let mut args = vec![
        "check",
        "--manifest-path",
        manifest.to_str().unwrap(),
        "--contract",
        contract.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    run(&args)
}

#[test]
fn clean_fixture_exits_zero() {
    let (code, stdout, _) = check("clean", &["--format", "human"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("passed"), "{stdout}");
}

#[test]
fn violation_fixture_exits_one() {
    let (code, stdout, _) = check("banned-crate-dep", &["--format", "human"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("AA-RS-001"), "{stdout}");
}

#[test]
fn bad_contract_exits_two() {
    let (code, _, stderr) = check("bad-contract", &[]);
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn unknown_schema_version_exits_two() {
    let (code, _, stderr) = check("unknown-version", &[]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("unsupported schema version"), "{stderr}");
}

#[test]
fn unresolved_warns_by_default_but_fails_strict() {
    let (code, stdout, _) = check("unresolved", &["--format", "human"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("AA-RS-008"), "{stdout}");

    let (code, stdout, _) = check("unresolved", &["--format", "human", "--strict"]);
    assert_eq!(code, 2, "{stdout}");
    assert!(stdout.contains("AA-RS-008"), "{stdout}");
}

#[test]
fn unresolved_process_only_is_warning_then_strict_exit_two() {
    // AA-RS-015 alone: non-strict is a warning (exit 0), strict is an
    // analysis gap like AA-RS-008 (exit 2, not 1).
    let (code, stdout, _) = check("process-dynamic-only", &["--format", "human"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("AA-RS-015"), "{stdout}");
    assert!(!stdout.contains("AA-RS-014"), "{stdout}");

    let (code, stdout, _) = check("process-dynamic-only", &["--format", "human", "--strict"]);
    assert_eq!(code, 2, "{stdout}");
    assert!(stdout.contains("AA-RS-015"), "{stdout}");
}

#[test]
fn json_output_is_valid_and_sorted() {
    let (code, stdout, _) = check("banned-crate-dep", &["--format", "json"]);
    assert_eq!(code, 1, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("stdout is valid JSON");
    let items = value.as_array().expect("top-level array");
    assert!(!items.is_empty());
    let keys: Vec<String> = items
        .iter()
        .map(|item| {
            format!(
                "{}|{}|{}",
                item["rule_id"].as_str().unwrap_or_default(),
                item["file"].as_str().unwrap_or_default(),
                item["message"].as_str().unwrap_or_default()
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(
        keys, sorted,
        "diagnostics must be deterministically ordered"
    );
}

#[test]
fn repeated_runs_are_byte_identical() {
    // R4/D determinism counts: byte identity plus explicit diagnostic
    // counts, so a silent row drop can never hide behind equal exits.
    let first = check("banned-crate-dep", &["--format", "json"]);
    let second = check("banned-crate-dep", &["--format", "json"]);
    assert_eq!(first.0, second.0);
    assert_eq!(first.1, second.1);
    let first_json: serde_json::Value = serde_json::from_str(&first.1).unwrap();
    let second_json: serde_json::Value = serde_json::from_str(&second.1).unwrap();
    let first_items = first_json.as_array().expect("top-level array");
    let second_items = second_json.as_array().expect("top-level array");
    assert!(!first_items.is_empty(), "fixture must yield findings");
    assert_eq!(
        first_items.len(),
        second_items.len(),
        "diagnostic counts must be stable across runs"
    );
    assert_eq!(first.0, 1, "violating fixture must exit 1");
}

#[test]
fn explain_and_graph_work() {
    let root = fixture("clean");
    let manifest = root.join("Cargo.toml").to_str().unwrap().to_string();
    let contract = root
        .join("architecture.contract.json")
        .to_str()
        .unwrap()
        .to_string();

    let (code, stdout, _) = run(&[
        "explain",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
    ]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("app"), "{stdout}");

    let (code, stdout, _) = run(&[
        "graph",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(value
        .as_array()
        .unwrap()
        .iter()
        .any(|edge| { edge["from"] == "fx_app" && edge["to"] == "fx_core" }));
}

#[test]
fn self_check_passes() {
    // Dogfooding: this repository's own contract must stay green.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = root.join("Cargo.toml");
    let contract = root.join("architecture.contract.json");
    let (code, stdout, stderr) = run(&[
        "check",
        "--manifest-path",
        manifest.to_str().unwrap(),
        "--contract",
        contract.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
}

#[test]
fn help_and_version_exit_zero() {
    let (code, _, _) = run(&["--help"]);
    assert_eq!(code, 0);
    let (code, stdout, _) = run(&["--version"]);
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn init_creates_a_contract() {
    let dir = std::env::temp_dir().join(format!(
        "aa-rs-init-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
    let manifest = dir.join("Cargo.toml").to_str().unwrap().to_string();
    let (code, _, stderr) = run(&["init", "--manifest-path", &manifest]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("architecture.contract.json").exists());
    // Second init without --force refuses to overwrite.
    let (code, _, _) = run(&["init", "--manifest-path", &manifest]);
    assert_eq!(code, 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn init_refuses_outside_manifest_dir_without_force() {
    let dir = std::env::temp_dir().join(format!(
        "aa-rs-init-guard-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("Cargo.toml");
    std::fs::write(&manifest, "[workspace]\n").unwrap();
    let outside = dir.join("elsewhere").join("architecture.contract.json");
    let (code, _, stderr) = run(&[
        "init",
        "--manifest-path",
        manifest.to_str().unwrap(),
        "--contract",
        outside.to_str().unwrap(),
    ]);
    assert_eq!(code, 2, "{stderr}");
    assert!(!outside.exists());
    std::fs::remove_dir_all(&dir).ok();
}

// --- Lane E (SARIF): validity + real violation-rejection e2e in temp copies. ---

fn copy_dir_recursive(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let to = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_recursive(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn temp_copy_of_fixture(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-rs-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).ok();
    }
    copy_dir_recursive(&fixture(name), &dir);
    dir
}

fn check_at(root: &Path, extra: &[&str]) -> (i32, String, String) {
    let manifest = root.join("Cargo.toml");
    let contract = root.join("architecture.contract.json");
    let manifest_s = manifest.to_str().unwrap().to_string();
    let contract_s = contract.to_str().unwrap().to_string();
    let mut args = vec![
        "check",
        "--manifest-path",
        manifest_s.as_str(),
        "--contract",
        contract_s.as_str(),
    ];
    args.extend_from_slice(extra);
    run(&args)
}

#[test]
fn sarif_output_is_valid_with_rule_descriptors() {
    let (code, stdout, _) = check("banned-crate-dep", &["--format", "sarif"]);
    assert_eq!(code, 1, "{stdout}");
    let value: serde_json::Value =
        serde_json::from_str(&stdout).expect("stdout is valid JSON (SARIF)");
    assert_eq!(value["version"], "2.1.0", "SARIF version must be 2.1.0");
    let runs = value["runs"].as_array().expect("runs array");
    assert_eq!(runs.len(), 1);
    let driver = &runs[0]["tool"]["driver"];
    assert_eq!(driver["name"], "cargo-architecture");
    let rules = driver["rules"].as_array().expect("ruleDescriptors");
    assert!(!rules.is_empty(), "ruleDescriptors must not be empty");
    for want in ["AA-RS-001", "AA-RS-002", "AA-RS-003", "AA-RS-004"] {
        assert!(
            rules.iter().any(|rule| rule["id"] == want),
            "ruleDescriptors must contain {want}: {rules:?}"
        );
    }
    for want in ["AA-RS-005", "AA-RS-006", "AA-RS-008"] {
        assert!(
            rules.iter().any(|rule| rule["id"] == want),
            "ruleDescriptors must contain {want}: {rules:?}"
        );
    }
    let results = runs[0]["results"].as_array().expect("results array");
    assert!(!results.is_empty(), "violating fixture must yield results");
    assert!(
        results.iter().any(|result| result["ruleId"] == "AA-RS-001"),
        "expected AA-RS-001 result: {results:?}"
    );
    for result in results {
        assert!(result["ruleId"].is_string(), "{result:?}");
        assert!(result["message"]["text"].is_string(), "{result:?}");
        let level = result["level"].as_str().unwrap_or("");
        assert!(
            ["error", "warning", "note", "none"].contains(&level),
            "unexpected level {level:?}"
        );
    }
}

#[test]
fn sarif_clean_fixture_has_no_results_and_exits_zero() {
    let (code, stdout, _) = check("clean", &["--format", "sarif"]);
    assert_eq!(code, 0, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["version"], "2.1.0");
    let results = value["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(results.is_empty(), "clean fixture must yield no results");
}

#[test]
fn sarif_rejects_real_violation_in_temp_copy() {
    // RED proof: copy the green `clean` fixture, then introduce a genuine
    // contract violation (deny the app -> core edge the code relies on).
    // The checker must refuse it with exit 1 in both human and SARIF forms.
    let dir = temp_copy_of_fixture("clean", "sarif-e2e");
    let contract_path = dir.join("architecture.contract.json");
    let mut contract: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&contract_path).unwrap()).unwrap();
    contract["rules"]["deny"] = serde_json::json!([
        { "from": "app", "to": "core", "reason": "E2E probe: app must not depend on core." }
    ]);
    std::fs::write(
        &contract_path,
        serde_json::to_string_pretty(&contract).unwrap() + "\n",
    )
    .unwrap();

    let (code, stdout, _) = check_at(&dir, &["--format", "human"]);
    assert_eq!(code, 1, "violated temp copy must exit 1: {stdout}");
    assert!(stdout.contains("AA-RS-001"), "{stdout}");

    let (code, stdout, _) = check_at(&dir, &["--format", "sarif"]);
    assert_eq!(code, 1, "violated temp copy must exit 1 (sarif): {stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let results = value["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(results.iter().any(|result| result["ruleId"] == "AA-RS-001"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn diff_smoke_reports_weakening_and_accepts_ok() {
    // Lane C (R3) smoke: `diff` flags a weakening candidate (AA-RS-013)
    // and accepts the passing pair cleanly.
    let root = fixture("tamper-deny-deletion");
    let trusted = root.join("trusted.contract.json");
    let weakening = root.join("candidate.contract.json");
    let ok = root.join("candidate-ok.contract.json");
    let (code, stdout, _) = run(&[
        "diff",
        "--trusted",
        trusted.to_str().unwrap(),
        "--candidate",
        weakening.to_str().unwrap(),
        "--strict",
    ]);
    assert_eq!(
        code, 1,
        "weakening diff must exit 1 under --strict: {stdout}"
    );
    assert!(stdout.contains("AA-RS-013"), "{stdout}");
    let (code, stdout, _) = run(&[
        "diff",
        "--trusted",
        trusted.to_str().unwrap(),
        "--candidate",
        ok.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "passing pair must exit 0: {stdout}");
}

#[test]
fn sarif_rejects_real_unsafe_violation_in_temp_copy() {
    // Second RED proof via source edit: inject `unsafe` into the green
    // fixture whose contract denies it. Must exit 1 with AA-RS-006.
    let dir = temp_copy_of_fixture("clean", "sarif-unsafe");
    let lib_rs = dir.join("crates/fx_app/src/lib.rs");
    let mut source = std::fs::read_to_string(&lib_rs).unwrap();
    source.push_str("\n#[allow(dead_code)]\nfn probe_unsafe() -> u32 { unsafe { 1 } }\n");
    std::fs::write(&lib_rs, source).unwrap();
    let (code, stdout, _) = check_at(&dir, &["--format", "sarif"]);
    assert_eq!(code, 1, "unsafe temp copy must exit 1: {stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let results = value["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(
        results.iter().any(|result| result["ruleId"] == "AA-RS-006"),
        "expected AA-RS-006: {results:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- R3 lane B (RED): full rule-registry coverage + graph features. ---
// These are the failing negative tests for this lane: SARIF descriptors
// must cover the canonical registry (AA-RS-001-006,008-013) and the
// descriptor set must equal the emitted result-ID set contract (every
// emitted ruleId has a descriptor); graph human+JSON must expose the
// Cargo `features` recorded on each edge.

const R3_EXPECTED_RULE_IDS: &[&str] = &[
    "AA-RS-001",
    "AA-RS-002",
    "AA-RS-003",
    "AA-RS-004",
    "AA-RS-005",
    "AA-RS-006",
    "AA-RS-008",
    "AA-RS-009",
    "AA-RS-010",
    "AA-RS-011",
    "AA-RS-012",
    "AA-RS-013",
    "AA-RS-014",
    "AA-RS-015",
];

#[test]
fn r3_sarif_descriptors_cover_full_registry() {
    let (code, stdout, _) = check("banned-crate-dep", &["--format", "sarif"]);
    assert_eq!(code, 1, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rules = value["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("ruleDescriptors");
    let ids: Vec<&str> = rules
        .iter()
        .filter_map(|rule| rule["id"].as_str())
        .collect();
    for want in R3_EXPECTED_RULE_IDS {
        assert!(
            ids.contains(want),
            "SARIF descriptors must contain {want}: {ids:?}"
        );
    }
    assert_eq!(
        ids.len(),
        R3_EXPECTED_RULE_IDS.len(),
        "descriptor set must equal the canonical registry (no extras): {ids:?}"
    );
    // Every descriptor carries the stable SARIF fields.
    for rule in rules {
        assert!(rule["name"].is_string(), "{rule:?}");
        assert!(rule["shortDescription"]["text"].is_string(), "{rule:?}");
        assert!(rule["helpUri"].is_string(), "{rule:?}");
    }
}

#[test]
fn r3_sarif_emitted_ids_are_subset_of_descriptors() {
    // R4/D (B F-04): renamed to state the actual subset semantics. The
    // descriptor set always covers the full canonical registry (see
    // `r3_sarif_descriptors_cover_full_registry`); the emitted result IDs
    // need only be a subset (a clean run emits zero results but still
    // carries every descriptor). Fail-closed direction: no orphan finding
    // without a descriptor.
    let (code, stdout, _) = check("banned-crate-dep", &["--format", "sarif"]);
    assert_eq!(code, 1, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rules = value["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("ruleDescriptors");
    let results = value["runs"][0]["results"]
        .as_array()
        .expect("results array");
    let descriptor_ids: std::collections::BTreeSet<&str> = rules
        .iter()
        .filter_map(|rule| rule["id"].as_str())
        .collect();
    for result in results {
        let id = result["ruleId"].as_str().expect("ruleId string");
        assert!(
            descriptor_ids.contains(id),
            "emitted {id} has no SARIF descriptor: {result:?}"
        );
    }
}

#[test]
fn r3_identical_finding_across_three_formats() {
    // R4/D (B F-05): the same genuine violations must surface with the
    // same IDs, the same total/per-rule counts, and the same messages in
    // all three `check` formats; exit codes are unchanged (1 = violations).
    // ID presence alone would hide a format that drops or duplicates rows.
    let (human_code, human_out, _) = check("banned-crate-dep", &["--format", "human"]);
    let (json_code, json_out, _) = check("banned-crate-dep", &["--format", "json"]);
    let (sarif_code, sarif_out, _) = check("banned-crate-dep", &["--format", "sarif"]);
    assert_eq!(human_code, 1, "{human_out}");
    assert_eq!(json_code, 1, "{json_out}");
    assert_eq!(sarif_code, 1, "{sarif_out}");
    let json: serde_json::Value = serde_json::from_str(&json_out).unwrap();
    let items = json.as_array().expect("top-level array");
    assert!(!items.is_empty(), "fixture must yield findings: {json_out}");
    let sarif: serde_json::Value = serde_json::from_str(&sarif_out).unwrap();
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    // Total counts agree across formats (human total from the summary line).
    let human_total: usize = human_out
        .lines()
        .find_map(|line| line.strip_suffix(" finding(s)."))
        .and_then(|count| count.trim().parse().ok())
        .expect("human output ends with a `<n> finding(s).` summary");
    assert_eq!(
        human_total,
        items.len(),
        "human total must equal JSON row count:\n{human_out}\n{json_out}"
    );
    assert_eq!(
        results.len(),
        items.len(),
        "SARIF result count must equal JSON row count:\n{sarif_out}\n{json_out}"
    );
    // Per-rule counts agree (AA-RS-001 must be present and identical).
    let json_rule_count = items
        .iter()
        .filter(|item| item["rule_id"] == "AA-RS-001")
        .count();
    assert!(json_rule_count >= 1, "{json_out}");
    let human_rule_count = human_out
        .lines()
        .filter(|line| line.contains("[AA-RS-001]"))
        .count();
    let sarif_rule_count = results
        .iter()
        .filter(|result| result["ruleId"] == "AA-RS-001")
        .count();
    assert_eq!(
        human_rule_count, json_rule_count,
        "human AA-RS-001 line count must match JSON:\n{human_out}\n{json_out}"
    );
    assert_eq!(
        sarif_rule_count, json_rule_count,
        "SARIF AA-RS-001 count must match JSON:\n{sarif_out}\n{json_out}"
    );
    // Messages agree: every JSON message surfaces verbatim in the human
    // line and in the SARIF result text.
    let sarif_texts: Vec<&str> = results
        .iter()
        .filter_map(|result| result["message"]["text"].as_str())
        .collect();
    for item in items {
        let message = item["message"].as_str().expect("message string");
        assert!(
            human_out.contains(message),
            "human output must carry message {message:?}:\n{human_out}"
        );
        assert!(
            sarif_texts.contains(&message),
            "SARIF output must carry message {message:?}:\n{sarif_out}"
        );
    }
}

#[test]
fn r3_graph_outputs_include_features() {
    let root = fixture("clean");
    let manifest = root.join("Cargo.toml").to_str().unwrap().to_string();
    let contract = root
        .join("architecture.contract.json")
        .to_str()
        .unwrap()
        .to_string();
    let (code, stdout, _) = run(&[
        "graph",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let edges = value.as_array().expect("edges array");
    assert!(!edges.is_empty());
    for edge in edges {
        assert!(
            edge.get("features")
                .is_some_and(|features| features.is_array()),
            "graph JSON edges must include `features`: {edge:?}"
        );
    }
    let (code, stdout, _) = run(&[
        "graph",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
    ]);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("features"),
        "graph human output must include features: {stdout}"
    );
}

// --- R4 lane F: install + exit-code pins (append-only). ---
// These tests pin the documented install path and the exit-code contract
// arms not covered above. They add no analysis logic and touch no
// existing test.

#[test]
fn r4_install_from_path_then_checks_clean_fixture() {
    // Documents `cargo install --path crates/cargo-architecture`: install
    // into a temp root (offline; deps already in the cargo cache), then
    // the installed binary must report its version and pass the clean
    // fixture with exit 0.
    let root = std::env::temp_dir().join(format!(
        "aa-rs-install-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    if root.exists() {
        std::fs::remove_dir_all(&root).ok();
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let status = std::process::Command::new("cargo")
        .args([
            "install",
            "--path",
            "crates/cargo-architecture",
            "--root",
            root.to_str().unwrap(),
            "--offline",
        ])
        .current_dir(&workspace)
        .status()
        .expect("cargo install runs");
    assert!(status.success(), "cargo install --path must succeed");
    let installed = root.join("bin").join(format!(
        "cargo-architecture{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(installed.is_file(), "installed binary exists");
    let output = std::process::Command::new(&installed)
        .arg("--version")
        .output()
        .expect("installed binary runs");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cargo-architecture"), "{stdout}");
    let clean = fixture("clean");
    let output = std::process::Command::new(&installed)
        .args([
            "check",
            "--manifest-path",
            clean.join("Cargo.toml").to_str().unwrap(),
            "--contract",
            clean.join("architecture.contract.json").to_str().unwrap(),
        ])
        .output()
        .expect("installed binary checks");
    assert_eq!(
        output.status.code(),
        Some(0),
        "installed binary must pass the clean fixture: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn r4_strict_clean_fixture_still_exits_zero() {
    // CI's strict job relies on this: the clean fixture has no gaps, so
    // `--strict` must stay exit 0.
    let (code, stdout, _) = check("clean", &["--format", "human", "--strict"]);
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn r4_check_missing_manifest_exits_two() {
    let (code, _, stderr) = run(&[
        "check",
        "--manifest-path",
        "/nonexistent-aa-rs/Cargo.toml",
        "--contract",
        "/nonexistent-aa-rs/architecture.contract.json",
    ]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("manifest not found"), "{stderr}");
}

#[test]
fn r4_explain_and_graph_reject_sarif_format() {
    // `--format sarif` is only supported for `check`; the other
    // subcommands must refuse it with exit 2.
    let root = fixture("clean");
    let manifest = root.join("Cargo.toml").to_str().unwrap().to_string();
    let contract = root
        .join("architecture.contract.json")
        .to_str()
        .unwrap()
        .to_string();
    let (code, _, stderr) = run(&[
        "explain",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
        "--format",
        "sarif",
    ]);
    assert_eq!(code, 2, "{stderr}");
    let (code, _, stderr) = run(&[
        "graph",
        "--manifest-path",
        &manifest,
        "--contract",
        &contract,
        "--format",
        "sarif",
    ]);
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn r4_diff_missing_files_exit_two() {
    // Unresolvable diff inputs are analysis errors (exit 2), never clean.
    let (code, _, stderr) = run(&[
        "diff",
        "--trusted",
        "/nonexistent-aa-rs/trusted.json",
        "--candidate",
        "/nonexistent-aa-rs/candidate.json",
    ]);
    assert_eq!(code, 2, "{stderr}");
}

// --- Issue #68: common result envelope, HEAD evidence, adoption metrics. ---
// The envelope is additive: legacy formats and exit codes are asserted
// unchanged alongside it.

fn json_report(name: &str, extra: &[&str]) -> (i32, serde_json::Value) {
    let mut args = vec!["--format", "json-report"];
    args.extend_from_slice(extra);
    let (code, stdout, stderr) = check(name, &args);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("json-report must be valid JSON: {error}\nstdout: {stdout}\nstderr: {stderr}")
    });
    (code, value)
}

fn assert_sha256_field(value: &serde_json::Value) -> &str {
    let digest = value.as_str().unwrap_or_default();
    let hex = digest
        .strip_prefix("sha256:")
        .unwrap_or_else(|| panic!("digest must start with sha256:, got {digest:?}"));
    assert_eq!(hex.len(), 64, "digest hex must be 64 chars: {digest:?}");
    assert!(
        hex.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "digest must be lowercase hex: {digest:?}"
    );
    digest
}

#[test]
fn json_report_envelope_shape_on_clean_fixture() {
    let (code, report) = json_report("clean", &[]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["tool"]["name"], "cargo-architecture");
    assert_eq!(report["command"], "check");
    assert_eq!(report["outcome"], "PASS");
    assert_eq!(report["status"]["state"], "executed");
    assert_eq!(report["status"]["result"], "pass");
    assert_eq!(report["exit_code"], 0);
    // During development the enclosing repository may be dirty; HEAD
    // evidence is then deliberately withheld (`head-dirty`). When present it
    // must be a full SHA.
    if let Some(resolved) = report["head"]["resolved"].as_str() {
        assert_eq!(report["head"]["requested"], "HEAD");
        assert_eq!(resolved.len(), 40, "resolved HEAD must be a full SHA");
        assert!(resolved.chars().all(|c| c.is_ascii_hexdigit()));
    } else {
        assert!(
            report["status"]["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("head-dirty"),
            "{}",
            report["status"]
        );
    }
    assert_sha256_field(&report["contract"]["digest"]);
    assert_eq!(report["contract"]["source"], "explicit");
    assert!(report["coverage"]["analyzed_targets"].as_u64().unwrap() >= 1);
    assert!(report["coverage"]["by_reason"].is_object());
    assert!(report["diagnostics"].is_array());
    assert!(report["duration_ms"].is_u64());
    let metrics = &report["metrics"];
    for key in [
        "duration_ms",
        "diagnostics_total",
        "by_rule",
        "by_severity",
        "unresolved_count",
        "files_analyzed",
    ] {
        assert!(metrics.get(key).is_some(), "metrics.{key} missing");
    }
    // No invented percentage anywhere in coverage.
    let coverage = report["coverage"].to_string();
    assert!(!coverage.contains('%'), "{coverage}");
}

#[test]
fn json_report_default_contract_source_is_candidate() {
    let root = fixture("clean");
    let manifest = root.join("Cargo.toml");
    let (code, stdout, stderr) = run(&[
        "check",
        "--manifest-path",
        manifest.to_str().unwrap(),
        "--format",
        "json-report",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["contract"]["source"], "candidate");
}

#[test]
fn json_report_violation_is_fail_and_keeps_exit_one() {
    let (code, report) = json_report("banned-crate-dep", &[]);
    assert_eq!(code, 1, "legacy exit code must not change");
    assert_eq!(report["outcome"], "FAIL");
    assert_eq!(report["status"]["state"], "executed");
    assert_eq!(report["status"]["result"], "fail");
    assert_eq!(report["exit_code"], 1);
    assert!(report["summary"]["errors"].as_u64().unwrap() >= 1);
    assert!(report["metrics"]["by_rule"].get("AA-RS-001").is_some());
}

#[test]
fn json_report_unresolved_is_pass_but_incomplete() {
    // Non-strict behavior is unchanged (exit 0), but coverage must say the
    // run was incomplete so a gate can decide.
    let (code, report) = json_report("unresolved", &[]);
    assert_eq!(code, 0);
    assert_eq!(report["outcome"], "PASS");
    assert_eq!(report["coverage"]["complete"], false);
    assert_eq!(report["coverage"]["unresolved"], 1);
    assert_eq!(report["coverage"]["by_reason"]["glob-import"], 1);
}

#[test]
fn legacy_json_has_no_reason_field() {
    // Diagnostic.reason is internal: the legacy bare array stays identical.
    let (code, stdout, _) = check("unresolved", &["--format", "json"]);
    assert_eq!(code, 0);
    let items: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    for item in items.as_array().unwrap() {
        assert!(
            item.get("reason").is_none(),
            "legacy JSON must not gain a reason field: {item}"
        );
    }
}

#[test]
fn json_report_head_evidence_null_never_fabricated() {
    // An explicit unresolved --head is rejected (exit 2) and still never
    // fabricates a SHA.
    let (code, report) = json_report("clean", &["--head", "does-not-exist"]);
    assert_eq!(code, 2, "an explicit unresolved --head is rejected");
    assert_eq!(report["outcome"], "ERROR");
    assert!(report["head"]["requested"].is_null());
    assert!(report["head"]["resolved"].is_null());
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-unresolved"),
        "{}",
        report["status"]
    );

    // Non-git copy, default path: no git metadata, both fields null, exit 0.
    let dir = temp_copy_of_fixture("clean", "head-nogit");
    let (code, stdout, _) = check_at(&dir, &["--format", "json-report"]);
    assert_eq!(code, 0);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(report["head"]["requested"].is_null());
    assert!(report["head"]["resolved"].is_null());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn json_report_contract_digest_tracks_exact_file_bytes() {
    let dir = temp_copy_of_fixture("clean", "digest");
    let contract = dir.join("architecture.contract.json");
    let (_, before, _) = check_at(&dir, &["--format", "json-report"]);
    let before: serde_json::Value = serde_json::from_str(&before).unwrap();
    let first = before["contract"]["digest"].as_str().unwrap().to_string();
    assert_sha256_field(&before["contract"]["digest"]);

    // A whitespace-only edit changes the bytes (and therefore the digest)
    // even though the parsed contract is identical.
    let mut text = std::fs::read_to_string(&contract).unwrap();
    text.push('\n');
    std::fs::write(&contract, text).unwrap();
    let (_, after, _) = check_at(&dir, &["--format", "json-report"]);
    let after: serde_json::Value = serde_json::from_str(&after).unwrap();
    let second = after["contract"]["digest"].as_str().unwrap().to_string();
    assert_ne!(
        first, second,
        "digest must cover exact bytes, not semantics"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// First available Python interpreter, if any. The common gate is Python;
/// the cross-boundary test skips on hosts without one instead of failing.
fn python_interpreter() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|candidate| {
        Command::new(candidate)
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    })
}

#[test]
fn error_envelope_from_the_binary_is_accepted_by_the_common_gate() {
    // F1 cross-boundary guard: the *real* Rust envelope (here an ERROR run
    // with `result: "not-evaluated"`) must satisfy the Python gate's
    // vocabulary. A snake_case `not_evaluated` would be rejected there.
    let Some(python) = python_interpreter() else {
        eprintln!("skipping cross-boundary gate test: no Python interpreter");
        return;
    };
    let dir = temp_copy_of_fixture("clean", "error-envelope");
    let contract = dir.join("architecture.contract.json");
    std::fs::write(&contract, "{ not valid json").unwrap();

    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report"]);
    assert_eq!(code, 2, "{stderr}");
    let envelope: serde_json::Value =
        serde_json::from_str(&stdout).expect("json-report must emit an ERROR envelope");
    assert_eq!(envelope["outcome"], "ERROR");
    assert_eq!(envelope["status"]["state"], "error");
    assert_eq!(envelope["status"]["result"], "not-evaluated");
    assert_eq!(envelope["exit_code"], 2);
    assert!(
        envelope["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("invalid contract"),
        "{}",
        envelope["status"]
    );

    // Legacy formats stay unchanged on the same failure: stderr only.
    let (legacy_code, legacy_stdout, _) = check_at(&dir, &["--format", "json"]);
    assert_eq!(legacy_code, 2);
    assert!(
        legacy_stdout.trim().is_empty(),
        "legacy formats must not gain an envelope: {legacy_stdout}"
    );

    let envelope_path = dir.join("envelope.json");
    std::fs::write(&envelope_path, &stdout).unwrap();
    let config_path = dir.join("gate.json");
    let config = serde_json::json!({
        "schema_version": 1,
        "expected_head": serde_json::Value::Null,
        "analyzers": [{
            "id": "cargo-architecture",
            "result": envelope_path.to_str().unwrap(),
            "required": false,
            "allow_skip": false,
            "trusted_contract_digest": serde_json::Value::Null,
            "max_important_unresolved": 0
        }]
    });
    std::fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();
    let gate =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/analyzer-gate/analyzer_gate.py");
    let output = Command::new(python)
        .arg(&gate)
        .arg("--config")
        .arg(&config_path)
        .output()
        .expect("python gate runs");
    let gate_stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "gate must accept the real ERROR envelope: {gate_stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let gate_report: serde_json::Value = serde_json::from_str(&gate_stdout).unwrap();
    assert_eq!(gate_report["outcome"], "PASS");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metrics_out_appends_one_jsonl_record_per_run_and_is_off_by_default() {
    let dir = std::env::temp_dir().join(format!(
        "aa-rs-metrics-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let off_dir = dir.join("off-by-default");
    std::fs::create_dir_all(&off_dir).unwrap();
    // A git workspace keeps the HEAD record meaningful regardless of whether
    // the enclosing repository is dirty during development.
    let workspace = init_git_workspace("metrics-head");

    // Off by default: a run without the flag creates no JSONL file at all.
    let (code, _, _) = check_at(&workspace, &[]);
    assert_eq!(code, 0);
    let jsonl_files: Vec<_> = std::fs::read_dir(&off_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    assert!(
        jsonl_files.is_empty(),
        "--metrics-out must be off by default, found {jsonl_files:?}"
    );

    // With the flag: one appended record per run.
    let log = off_dir.join("metrics.jsonl");
    let log_s = log.to_str().unwrap().to_string();
    for _ in 0..2 {
        let (code, _, stderr) = check_at(&workspace, &["--metrics-out", &log_s]);
        assert_eq!(code, 0, "{stderr}");
    }
    assert!(log.exists(), "--metrics-out must create the log file");
    let lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines.len(), 2, "one record per run, appended");
    for line in &lines {
        let record: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(record["outcome"], "PASS");
        assert_eq!(record["exit_code"], 0);
        assert_sha256_field(&record["contract_digest"]);
        assert!(record["head"]["resolved"].as_str().unwrap().len() == 40);
        assert!(record["diagnostics_total"].is_u64());
        assert!(record["by_rule"].is_object());
        assert!(record["by_severity"].is_object());
        assert!(record["unresolved_count"].is_u64());
        assert!(record["files_analyzed"].is_u64());
        assert!(record["duration_ms"].is_u64());
        assert!(record["timestamp_unix_ms"].is_u64());
    }
    std::fs::remove_dir_all(&workspace).ok();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn coverage_baseline_reports_unchanged_new_and_resolved() {
    let baseline = |name: &str| -> String {
        fixture("coverage-baseline")
            .join(name)
            .to_str()
            .unwrap()
            .to_string()
    };

    // Unchanged: no new counts, the ratchet does not fail.
    let (code, report) = json_report(
        "unresolved",
        &["--coverage-baseline", &baseline("unchanged.json")],
    );
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage_diff"]["regressed"], false);
    assert!(report["coverage_diff"]["new"]["by_reason"]
        .as_object()
        .unwrap()
        .is_empty());

    // New unresolved: visible in the diff and the ratchet fails even though
    // the analyzer itself has no error. A baseline can never hide it.
    let (code, report) = json_report(
        "unresolved",
        &["--coverage-baseline", &baseline("new.json")],
    );
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["outcome"], "FAIL");
    assert_eq!(report["coverage_diff"]["regressed"], true);
    assert_eq!(
        report["coverage_diff"]["new"]["by_reason"]["glob-import"],
        1
    );
    assert_eq!(report["coverage_diff"]["new"]["by_layer"]["glob"], 1);
    // The live coverage is unchanged: the baseline only annotates.
    assert_eq!(report["coverage"]["unresolved"], 1);

    // Resolved: a stored count above the current one is reported as resolved
    // and does not fail the ratchet. A full report is accepted as baseline.
    let (code, report) = json_report(
        "unresolved",
        &["--coverage-baseline", &baseline("resolved.json")],
    );
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage_diff"]["regressed"], false);
    assert_eq!(
        report["coverage_diff"]["resolved"]["by_reason"]["glob-import"],
        1
    );
    assert_eq!(report["coverage_diff"]["resolved"]["by_layer"]["glob"], 1);
}

#[test]
fn coverage_baseline_requires_json_report_and_readable_file() {
    let baseline = fixture("coverage-baseline")
        .join("unchanged.json")
        .to_str()
        .unwrap()
        .to_string();
    let (code, _, stderr) = check("unresolved", &["--coverage-baseline", &baseline]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("json-report"), "{stderr}");
    let (code, _, stderr) = check(
        "unresolved",
        &[
            "--format",
            "json-report",
            "--coverage-baseline",
            "/nonexistent-aa-rs/baseline.json",
        ],
    );
    assert_eq!(code, 2, "{stderr}");
}

#[test]
fn json_report_is_rejected_outside_check() {
    let root = fixture("clean");
    let manifest = root.join("Cargo.toml");
    let manifest = manifest.to_str().unwrap();
    for command in ["explain", "graph"] {
        let (code, _, stderr) = run(&[
            command,
            "--manifest-path",
            manifest,
            "--format",
            "json-report",
        ]);
        assert_eq!(code, 2, "{command}: {stderr}");
    }
    let contract = root.join("architecture.contract.json");
    let (code, _, stderr) = run(&[
        "diff",
        "--trusted",
        contract.to_str().unwrap(),
        "--candidate",
        contract.to_str().unwrap(),
        "--format",
        "json-report",
    ]);
    assert_eq!(code, 2, "{stderr}");
}

// --- PR #69 / Issue #68: explicit `--head` must describe the analyzed tree. ---

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-rs-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_head_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("app/src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"app\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("architecture.contract.json"),
        r#"{
  "schema_version": 1,
  "layers": [{ "name": "app", "crates": ["fx_app"] }],
  "rules": { "unsafe_policy": { "mode": "warn" } },
  "unclassified": { "mode": "allow" }
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("app/Cargo.toml"),
        "[package]\nname = \"fx_app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(root.join("app/src/lib.rs"), "pub fn value() -> u32 { 1 }\n").unwrap();
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=aa-test",
            "-c",
            "user.email=aa-test@example.com",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init_git_workspace(tag: &str) -> PathBuf {
    let dir = unique_temp_dir(tag);
    write_head_fixture(&dir);
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "A"]);
    dir
}

#[test]
fn explicit_head_matching_head_is_accepted() {
    let dir = init_git_workspace("head-match");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report", "--head", &sha]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["head"]["requested"], sha);
    assert_eq!(report["head"]["resolved"], sha);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_mismatching_worktree_head_is_rejected() {
    let dir = init_git_workspace("head-mismatch");
    let first = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("app/src/lib.rs"), "pub fn value() -> u32 { 2 }\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "B"]);
    let second = git(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["checkout", "-q", &first]);

    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report", "--head", &second]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("json-report must emit an ERROR envelope");
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-mismatch"),
        "{}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_nonexistent_revision_is_rejected() {
    let dir = init_git_workspace("head-unknown");
    let (code, stdout, stderr) = check_at(
        &dir,
        &["--format", "json-report", "--head", "does-not-exist"],
    );
    assert_eq!(code, 2, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-unresolved"),
        "{}",
        report["status"]
    );

    // Legacy formats keep empty stdout and exit 2.
    let (legacy_code, legacy_stdout, _) =
        check_at(&dir, &["--format", "json", "--head", "does-not-exist"]);
    assert_eq!(legacy_code, 2);
    assert!(legacy_stdout.trim().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_rejects_tracked_uncommitted_changes() {
    let dir = init_git_workspace("head-dirty-tracked");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("app/src/lib.rs"), "pub fn value() -> u32 { 99 }\n").unwrap();
    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report", "--head", &sha]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-dirty"),
        "{}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_rejects_untracked_analyzed_files() {
    let dir = init_git_workspace("head-dirty-untracked");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("app/src/extra.rs"),
        "pub fn extra() -> u32 { 7 }\n",
    )
    .unwrap();
    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report", "--head", &sha]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("extra.rs"),
        "{}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_without_git_fails_closed_and_default_path_is_unchanged() {
    let dir = unique_temp_dir("head-no-git");
    write_head_fixture(&dir);

    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report", "--head", "HEAD"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-unresolved"),
        "{}",
        report["status"]
    );

    // Default path (no --head) is unchanged: null head evidence, still PASS.
    let (code, stdout, stderr) = check_at(&dir, &["--format", "json-report"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["outcome"], "PASS");
    assert!(report["head"]["requested"].is_null());
    assert!(report["head"]["resolved"].is_null());
    std::fs::remove_dir_all(&dir).ok();
}

// --- PR #69 AA-R02-F1: HEAD evidence must match the ACTUAL analyzed set. ---

fn report_at(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value, String) {
    let mut args = vec!["--format", "json-report"];
    args.extend_from_slice(extra);
    let (code, stdout, stderr) = check_at(dir, &args);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null);
    (code, value, stderr)
}

/// Run the common gate over a real envelope with a pinned expected head.
fn run_gate_on(
    python: &str,
    dir: &Path,
    envelope: &serde_json::Value,
    expected_head: Option<&str>,
    required: bool,
) -> (i32, serde_json::Value) {
    let envelope_path = dir.join("gate-envelope.json");
    std::fs::write(
        &envelope_path,
        serde_json::to_string_pretty(envelope).unwrap(),
    )
    .unwrap();
    let config_path = dir.join("gate-config.json");
    let config = serde_json::json!({
        "schema_version": 1,
        "expected_head": expected_head,
        "analyzers": [{
            "id": envelope["tool"]["name"],
            "result": envelope_path.to_str().unwrap(),
            "required": required,
            "allow_skip": true,
            "trusted_contract_digest": envelope["contract"]["digest"],
            "max_important_unresolved": 1000
        }]
    });
    std::fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();
    let gate =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/analyzer-gate/analyzer_gate.py");
    let output = Command::new(python)
        .arg(gate)
        .arg("--config")
        .arg(&config_path)
        .output()
        .expect("python gate runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!(
            "gate must print JSON: {error}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap_or(-1), report)
}

fn reasons_contain(report: &serde_json::Value, reason: &str) -> bool {
    report["reasons"]
        .as_array()
        .map(|reasons| reasons.iter().any(|item| item == reason))
        .unwrap_or(false)
}

#[test]
fn dirty_worktree_report_without_head_is_not_head_verified() {
    let Some(python) = python_interpreter() else {
        eprintln!("skipping: no Python interpreter");
        return;
    };
    let dir = init_git_workspace("f1-dirty-untracked");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("app/src/extra.rs"),
        "pub fn extra() -> u32 { 7 }\n",
    )
    .unwrap();

    let (code, report, stderr) = report_at(&dir, &[]);
    assert_eq!(code, 0, "ordinary analysis keeps its exit code: {stderr}");
    assert_eq!(report["outcome"], "PASS");
    assert!(
        report["head"]["resolved"].is_null(),
        "a dirty worktree must not present HEAD as verified: {}",
        report["head"]
    );
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-dirty"),
        "{}",
        report["status"]
    );

    let (gate_code, gate_report) = run_gate_on(python, &dir, &report, Some(&sha), true);
    assert_eq!(
        gate_code, 1,
        "an expected-head gate must reject unverified evidence: {gate_report}"
    );
    assert!(reasons_contain(&gate_report, "result-head-missing"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tracked_change_report_without_head_is_not_head_verified() {
    let Some(python) = python_interpreter() else {
        eprintln!("skipping: no Python interpreter");
        return;
    };
    let dir = init_git_workspace("f1-dirty-tracked");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("app/src/lib.rs"), "pub fn value() -> u32 { 99 }\n").unwrap();

    let (code, report, stderr) = report_at(&dir, &[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        report["head"]["resolved"].is_null(),
        "modified tracked source must not present HEAD as verified: {}",
        report["head"]
    );
    let (gate_code, gate_report) = run_gate_on(python, &dir, &report, Some(&sha), true);
    assert_eq!(gate_code, 1, "{gate_report}");
    assert!(reasons_contain(&gate_report, "result-head-missing"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_rejects_untracked_rust_with_japanese_name() {
    let dir = init_git_workspace("f1-japanese");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("app/src/日本語.rs"),
        "pub fn nihongo() -> u32 { 1 }\n",
    )
    .unwrap();
    let (code, report, stderr) = report_at(&dir, &["--head", &sha]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-dirty"),
        "{}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_rejects_untracked_rust_with_space_in_name() {
    let dir = init_git_workspace("f1-quoted");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("app/src/with space.rs"),
        "pub fn spaced() -> u32 { 1 }\n",
    )
    .unwrap();
    let (code, report, stderr) = report_at(&dir, &["--head", &sha]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("with space.rs"),
        "quoted porcelain paths must still be identified: {}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_rejects_analyzed_ignored_rust_file() {
    let dir = init_git_workspace("f1-ignored");
    std::fs::write(dir.join(".gitignore"), "app/src/ignored.rs\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "ignore"]);
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("app/src/ignored.rs"),
        "pub fn ignored() -> u32 { 1 }\n",
    )
    .unwrap();

    let (code, report, stderr) = report_at(&dir, &["--head", &sha]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(report["outcome"], "ERROR");
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-dirty"),
        "{}",
        report["status"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn explicit_head_ignores_non_analyzed_untracked_files() {
    let dir = init_git_workspace("f1-logs");
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("metrics.jsonl"), "{\"run\": 1}\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "not analyzed\n").unwrap();
    let (code, report, stderr) = report_at(&dir, &["--head", &sha]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(report["head"]["resolved"], sha);
    std::fs::remove_dir_all(&dir).ok();
}

// --- PR #69 AA-R02-F2: tracked deletions/manifest changes invalidate HEAD. ---

fn assert_default_report_not_head_verified(python: &str, dir: &Path, sha: &str) {
    let (code, report, stderr) = report_at(dir, &[]);
    assert_eq!(code, 0, "ordinary analysis keeps its exit code: {stderr}");
    assert!(
        report["head"]["resolved"].is_null(),
        "a tracked worktree change must clear HEAD evidence: {}",
        report["head"]
    );
    assert!(
        report["status"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("head-dirty"),
        "{}",
        report["status"]
    );
    let (gate_code, gate_report) = run_gate_on(python, dir, &report, Some(sha), true);
    assert_eq!(
        gate_code, 1,
        "an expected-head gate must reject unverified evidence: {gate_report}"
    );
    assert!(reasons_contain(&gate_report, "result-head-missing"));
}

#[test]
fn deleted_tracked_rust_source_is_not_head_verified() {
    let Some(python) = python_interpreter() else {
        eprintln!("skipping: no Python interpreter");
        return;
    };
    let dir = init_git_workspace("f2-deleted");
    let contract_path = dir.join("architecture.contract.json");
    let mut contract: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&contract_path).unwrap()).unwrap();
    contract["rules"]["unsafe_policy"]["mode"] = serde_json::json!("deny");
    std::fs::write(
        &contract_path,
        serde_json::to_string_pretty(&contract).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("app/src/extra.rs"),
        "pub fn bad() -> u32 { unsafe { 1 } }\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "violation"]);
    let sha = git(&dir, &["rev-parse", "HEAD"]);

    // The committed extra.rs is a detectable contract violation.
    let (code, report, stderr) = report_at(&dir, &[]);
    assert_eq!(code, 1, "extra.rs must be detected: {report} {stderr}");
    assert!(
        report["metrics"]["by_rule"].get("AA-RS-006").is_some(),
        "{report}"
    );

    // Deleting it removes the violation from the analyzed set, but the
    // worktree is no longer the reported commit.
    std::fs::remove_file(dir.join("app/src/extra.rs")).unwrap();
    assert_default_report_not_head_verified(python, &dir, &sha);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn manifest_change_is_not_head_verified() {
    let Some(python) = python_interpreter() else {
        eprintln!("skipping: no Python interpreter");
        return;
    };
    let dir = init_multi_member_git_workspace("f2-manifest");
    let sha = git(&dir, &["rev-parse", "HEAD"]);

    // Sanity: the clean tree is head-verified.
    let (code, report, _) = report_at(&dir, &[]);
    assert_eq!(code, 0);
    assert_eq!(report["head"]["resolved"], sha);

    // The dependency is removed: the cargo graph changes while every Rust
    // source file stays byte-identical.
    let manifest = dir.join("app/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let changed = text.replace("[dependencies]\nfx_core = { path = \"../core\" }\n", "");
    assert_ne!(text, changed, "fixture must actually remove the dependency");
    std::fs::write(&manifest, changed).unwrap();

    assert_default_report_not_head_verified(python, &dir, &sha);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn staged_tracked_deletion_is_not_head_verified() {
    let Some(python) = python_interpreter() else {
        eprintln!("skipping: no Python interpreter");
        return;
    };
    let dir = init_git_workspace("f2-staged-delete");
    std::fs::write(
        dir.join("app/src/extra.rs"),
        "pub fn extra() -> u32 { 1 }\n",
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "extra"]);
    let sha = git(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["rm", "-q", "app/src/extra.rs"]);

    assert_default_report_not_head_verified(python, &dir, &sha);
    std::fs::remove_dir_all(&dir).ok();
}

fn init_multi_member_git_workspace(tag: &str) -> PathBuf {
    let dir = unique_temp_dir(tag);
    std::fs::create_dir_all(dir.join("app/src")).unwrap();
    std::fs::create_dir_all(dir.join("core/src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nmembers = [\"app\", \"core\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("architecture.contract.json"),
        r#"{
  "schema_version": 1,
  "layers": [
    { "name": "app", "crates": ["fx_app"] },
    { "name": "core", "crates": ["fx_core"] }
  ],
  "rules": {
    "allow": [{ "from": "app", "to": "core" }],
    "unsafe_policy": { "mode": "warn" }
  },
  "unclassified": { "mode": "allow" }
}
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("app/Cargo.toml"),
        "[package]\nname = \"fx_app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nfx_core = { path = \"../core\" }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("app/src/lib.rs"),
        "pub fn value() -> u32 { fx_core::value() }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("core/Cargo.toml"),
        "[package]\nname = \"fx_core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("core/src/lib.rs"), "pub fn value() -> u32 { 1 }\n").unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "A"]);
    dir
}

#[test]
fn trace_diff_localizes_dipir_abort_to_fifo_access() {
    let left = fixture("trace/dipir_abort_left.jsonl");
    let right = fixture("trace/dipir_abort_right.jsonl");
    let (code, stdout, stderr) = run(&[
        "trace-diff",
        "--left",
        left.to_str().unwrap(),
        "--right",
        right.to_str().unwrap(),
        "--domain",
        "xbus",
    ]);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("xbus_cmd"), "{stdout}");
    assert!(stdout.contains("state.dipir_current"), "{stdout}");
    assert!(stdout.contains("left:  true"), "{stdout}");
    assert!(stdout.contains("right: false"), "{stdout}");
}

#[test]
fn trace_diff_localizes_read_count_byte() {
    let left = fixture("trace/read_count_left.jsonl");
    let right = fixture("trace/read_count_right.jsonl");
    let (code, stdout, _) = run(&[
        "trace-diff",
        "--left",
        left.to_str().unwrap(),
        "--right",
        right.to_str().unwrap(),
        "--domain",
        "xbus",
        "--format",
        "json",
    ]);
    assert_eq!(code, 1, "{stdout}");
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON report");
    assert_eq!(report["divergence"]["event"], "xbus_cmd");
    assert_eq!(report["divergence"]["field"]["path"], "sector_count");
    assert_eq!(report["divergence"]["field"]["left"], "65536");
    assert_eq!(report["divergence"]["field"]["right"], "1");
}

#[test]
fn trace_diff_identical_traces_exit_zero() {
    let trace = fixture("trace/read_count_left.jsonl");
    let (code, stdout, _) = run(&[
        "trace-diff",
        "--left",
        trace.to_str().unwrap(),
        "--right",
        trace.to_str().unwrap(),
        "--domain",
        "xbus",
    ]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("no semantic divergence"), "{stdout}");
}

#[test]
fn trace_diff_json_reports_invariant_findings_without_divergence() {
    let trace = fixture("trace/dipir_abort_left.jsonl");
    let (code, stdout, stderr) = run(&[
        "trace-diff",
        "--left",
        trace.to_str().unwrap(),
        "--right",
        trace.to_str().unwrap(),
        "--domain",
        "xbus",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON report");
    assert!(report["divergence"].is_null(), "{report}");
    assert_eq!(
        report["left_violations"][0]["rule"],
        "fifo_access_while_dipir_current"
    );
    assert_eq!(
        report["right_violations"][0]["rule"],
        "fifo_access_while_dipir_current"
    );
}
