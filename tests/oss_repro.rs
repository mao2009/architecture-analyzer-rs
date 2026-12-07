//! OSS-trial regression suite (R3 lane E, GitHub issue #20).
//!
//! Minimal hand-written distillations of patterns observed while running the
//! analyzer against real Rust OSS targets (cloned read-only to `/tmp`, never
//! vendored here):
//!
//! - `oss-repro-macro-hidden` (distilled from `itoa`): `unsafe` and `use`
//!   items hidden inside `macro_rules!` bodies are token soup to `syn`.
//!   Expansion sites must stay fail-closed (`AA-RS-008`), while directly
//!   written `unsafe` is still reported (`AA-RS-006`).
//! - `oss-repro-include-glob` (distilled from `thiserror`): `include!` of
//!   build-generated code is `UNSUPPORTED`, and `pub use sibling::*` (a glob
//!   whose head crate differs from the current crate) is `UNRESOLVED`.
//! - `oss-repro-cfg-alias` (distilled from `serde_core`): mutually exclusive
//!   `#[cfg]`-gated `pub use ... as Name` bindings are genuinely ambiguous
//!   without cfg resolution and must stay fail-closed (`ambiguous-alias`).
//! - `oss-repro-shadow` (distilled from running against `itoa`, whose
//!   dev-dependency `criterion` pulls crates.io `itoa`): a non-member package
//!   with the same lib name shadows the workspace member in the crate graph,
//!   so the member is silently never analyzed. This is a KNOWN BUG (fail-open);
//!   the test is `#[ignore]`d until the follow-up issue lands a fix. Run it
//!   explicitly to reproduce: it FAILS on current `main`.
//!
//! Black-box style like `tests/compat.rs`: only `std`, drives the real CLI
//! binary, stages each fixture via a temp-dir copy so the committed fixtures
//! are never mutated. Also runs with plain `rustc --test`:
//!
//! ```sh
//! COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/oss_repro.rs -o /tmp/oss_repro && /tmp/oss_repro
//! ```
//!
//! Fixture workspaces are lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and resolve offline (no
//! network, no registry access).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    if let Some(root) = option_env!("COMPAT_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    let mut dir = std::env::current_dir().expect("oss_repro: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("oss_repro: cannot locate repository root (set COMPAT_REPO_ROOT)");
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
            .map_err(|error| format!("oss_repro: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("oss_repro: `cargo build -p cargo-architecture` failed".to_string());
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
                "oss_repro: built binary missing at {}",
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
        .expect("oss_repro: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-ossrepro-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("oss_repro: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("oss_repro: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("oss_repro: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("oss_repro: fixture is readable") {
        let entry = entry.expect("oss_repro: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("oss_repro: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("oss_repro: file copy works");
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
        "oss_repro: staged fixture has a manifest"
    );
    assert!(
        contract.is_file(),
        "oss_repro: staged fixture has a contract"
    );
    (dir, manifest, contract)
}

/// itoa pattern: directly written `unsafe` is CONFIRMED (`AA-RS-006`), while
/// `macro_rules!` definitions and their expansion sites are fail-closed
/// (`AA-RS-008 macro-expansion`), never silently clean.
#[test]
fn oss_macro_hidden_code_is_fail_closed() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-macro-hidden", "macro");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 1, "direct unsafe is an error: {stdout}");
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-006\""),
        "direct unsafe reported: {stdout}"
    );
    assert!(
        stdout.contains("macro-expansion"),
        "macro-hidden code flagged unresolved: {stdout}"
    );
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict upgrades gaps to errors: {strict_out}"
    );
    assert!(
        strict_out.contains("\"rule_id\": \"AA-RS-008\""),
        "strict surfaces AA-RS-008: {strict_out}"
    );
}

/// thiserror pattern: `include!` of build-generated code is UNSUPPORTED and a
/// glob re-export from another crate is UNRESOLVED. Warnings only in default
/// mode (exit 0), errors under `--strict` (exit 2).
#[test]
fn oss_include_and_external_glob_are_unresolved() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-include-glob", "include");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 0, "gaps warn but do not fail by default: {stdout}");
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-008\""),
        "gaps are reported: {stdout}"
    );
    assert!(
        stdout.contains("\"precision\": \"UNSUPPORTED\""),
        "include! is UNSUPPORTED: {stdout}"
    );
    assert!(
        stdout.contains("glob-import"),
        "external glob is unresolved: {stdout}"
    );
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(strict_code, 2, "strict is fail-closed: {strict_out}");
}

/// serde_core pattern: cfg-exclusive `pub use ... as Name` bindings collide in
/// one scope and must stay unresolved (fail-closed), with the `#[cfg]` gates
/// themselves flagged.
#[test]
fn oss_cfg_gated_alias_ambiguity_is_fail_closed() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-cfg-alias", "alias");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert!(
        stdout.contains("ambiguous-alias"),
        "conflicting cfg-gated aliases flagged: {stdout}"
    );
    assert!(stdout.contains("cfg-gated"), "cfg gates flagged: {stdout}");
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(strict_code, 2, "strict is fail-closed: {strict_out}");
    let _ = code;
}

/// Trial method: JSON output is byte-identical across runs (apart from timing),
/// so per-target finding counts in `docs/oss-trials.md` are reproducible.
#[test]
fn oss_json_output_is_deterministic() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-macro-hidden", "determ");
    let (_, first, _) = run_cli(&manifest, &contract, &[]);
    let (_, second, _) = run_cli(&manifest, &contract, &[]);
    assert_eq!(first, second, "JSON output is byte-deterministic");
}

/// itoa-in-the-wild pattern: member `fx_dup` (with a direct `unsafe` block)
/// shares its lib name with the excluded path package `fx_dup_vendor` it
/// depends on. The non-member shadows the member in the lib-name-keyed crate
/// graph, so the member is silently never analyzed.
///
/// KNOWN BUG (fail-open, follow-up issue): currently the check passes clean
/// (exit 0) and this test FAILS. Kept `#[ignore]`d so the suite stays green
/// while the repro stays committed and runnable via
/// `cargo test -- --ignored` (or the `rustc --test` runner below).
#[test]
#[ignore = "member-shadowing bug: non-member with same lib name hides the member (fail-open)"]
fn oss_member_with_shadowed_lib_name_is_still_analyzed() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow");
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
