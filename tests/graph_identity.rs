//! Graph-identity regression suite (R4 lane A, GitHub issue #30, closes #22).
//!
//! Member-shadowing fail-open: a non-member package sharing its lib name
//! with a workspace member must never hide the member. Unresolvable
//! identity is fail-closed (`AA-RS-008`, strict exit 2), never clean.
//!
//! Black-box style like `tests/oss_repro.rs`: only `std`, drives the real
//! CLI binary, stages the `oss-repro-shadow` fixture via a temp-dir copy so
//! the committed fixture is never mutated. Also runs with plain
//! `rustc --test`:
//!
//! ```sh
//! GRAPH_IDENTITY_REPO_ROOT=$PWD rustc --edition 2021 --test tests/graph_identity.rs -o /tmp/graph_identity && /tmp/graph_identity
//! ```
//!
//! Fixture workspaces are lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and resolve offline.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    if let Some(root) = option_env!("GRAPH_IDENTITY_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(root) = std::env::var("GRAPH_IDENTITY_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    let mut dir = std::env::current_dir().expect("graph_identity: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("graph_identity: cannot locate repository root (set GRAPH_IDENTITY_REPO_ROOT)");
        }
    }
}

fn binary() -> PathBuf {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let result = BUILT.get_or_init(|| {
        let root = repo_root();
        let status = Command::new("cargo")
            .args(["build", "-p", "cargo-architecture"])
            .current_dir(&root)
            .status()
            .map_err(|error| format!("graph_identity: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("graph_identity: `cargo build -p cargo-architecture` failed".to_string());
        }
        let name = if cfg!(windows) {
            "cargo-architecture.exe"
        } else {
            "cargo-architecture"
        };
        let path = root.join("target").join("debug").join(name);
        if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "graph_identity: built binary missing at {}",
                path.display()
            ))
        }
    });
    match result {
        Ok(path) => path.clone(),
        Err(error) => panic!("{error}"),
    }
}

fn run_cli(manifest: &Path, contract: &Path, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "check".to_string(),
        "--manifest-path".to_string(),
        manifest.to_string_lossy().into_owned(),
        "--contract".to_string(),
        contract.to_string_lossy().into_owned(),
        "--format".to_string(),
        "json".to_string(),
    ];
    args.extend(extra.iter().map(|item| item.to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("graph_identity: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_graph(manifest: &Path, contract: &Path) -> (i32, String) {
    let output = Command::new(binary())
        .args([
            "graph",
            "--manifest-path",
            &manifest.to_string_lossy(),
            "--contract",
            &contract.to_string_lossy(),
            "--format",
            "json",
        ])
        .output()
        .expect("graph_identity: CLI graph runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn run_sarif(manifest: &Path, contract: &Path, extra: &[&str]) -> (i32, String) {
    let mut args = vec![
        "check".to_string(),
        "--manifest-path".to_string(),
        manifest.to_string_lossy().into_owned(),
        "--contract".to_string(),
        contract.to_string_lossy().into_owned(),
        "--format".to_string(),
        "sarif".to_string(),
    ];
    args.extend(extra.iter().map(|item| item.to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("graph_identity: CLI sarif runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-graphid-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("graph_identity: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("graph_identity: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("graph_identity: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("graph_identity: fixture is readable") {
        let entry = entry.expect("graph_identity: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("graph_identity: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("graph_identity: file copy works");
        }
    }
}

fn stage_fixture(name: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = unique_temp_dir(tag);
    copy_dir(&repo_root().join("tests").join("fixtures").join(name), &dir);
    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    assert!(
        manifest.is_file(),
        "graph_identity: staged fixture has a manifest"
    );
    assert!(
        contract.is_file(),
        "graph_identity: staged fixture has a contract"
    );
    (dir, manifest, contract)
}

/// R4 lane A RED test: the workspace member `fx_dup` carries a direct
/// `unsafe` block. A same-named non-member (`fx_dup_vendor`, lib `fx_dup`)
/// must never hide the member: the member's `unsafe` stays reported
/// (`AA-RS-006`, exit 1), never a clean pass.
#[test]
fn member_with_shadowed_lib_is_still_analyzed() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow-member");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(
        code, 1,
        "member unsafe must be reported even when a same-named non-member exists: {stdout}"
    );
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-006\""),
        "member unsafe reported: {stdout}"
    );
}

/// Fail-closed: the lib-name collision itself is an unresolvable identity
/// (`AA-RS-008`). Default mode warns (exit stays 1 via the unsafe error);
/// `--strict` upgrades the gap to an error (exit 2), never clean.
#[test]
fn shadowed_identity_is_fail_closed_strict() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow-strict");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-008\""),
        "identity collision flagged unresolved in default mode: {stdout}"
    );
    let _ = code;
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict is fail-closed on identity collision: {strict_out}"
    );
    assert!(
        strict_out.contains("\"rule_id\": \"AA-RS-008\""),
        "strict surfaces AA-RS-008: {strict_out}"
    );
}

/// Determinism: two consecutive JSON runs are byte-identical, and the
/// member edge (`fx_dup -> fx_dup_vendor`) is present in `graph` output.
#[test]
fn graph_output_is_deterministic_and_member_preserving() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow-graph");
    let (_, first, _) = run_cli(&manifest, &contract, &[]);
    let (_, second, _) = run_cli(&manifest, &contract, &[]);
    assert_eq!(first, second, "JSON output is byte-deterministic");
    let (code, stdout) = run_graph(&manifest, &contract);
    assert_eq!(code, 0, "graph exits zero: {stdout}");
    assert!(
        stdout.contains("\"from\": \"fx_dup\"") && stdout.contains("\"to\": \"fx_dup_vendor\""),
        "member edge preserved in graph output: {stdout}"
    );
}

/// SARIF carries the same identity-safe findings: version 2.1.0,
/// rule descriptors include AA-RS-008, results include the member unsafe.
#[test]
fn sarif_contains_identity_markers() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow-sarif");
    let (code, stdout) = run_sarif(&manifest, &contract, &[]);
    assert_eq!(code, 1, "sarif preserves exit code: {stdout}");
    assert!(stdout.contains("\"version\": \"2.1.0\""), "sarif version: {stdout}");
    assert!(
        stdout.contains("AA-RS-006"),
        "sarif results include member unsafe: {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-008"),
        "sarif results/descriptors include unresolved identity: {stdout}"
    );
}
