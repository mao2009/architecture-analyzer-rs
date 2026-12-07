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
    let first = check("banned-crate-dep", &["--format", "json"]);
    let second = check("banned-crate-dep", &["--format", "json"]);
    assert_eq!(first.0, second.0);
    assert_eq!(first.1, second.1);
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
