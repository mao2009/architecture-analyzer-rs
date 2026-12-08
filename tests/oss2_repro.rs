//! OSS-trial regression suite (R4 lane E, GitHub issue #34, wave 2).
//!
//! Minimal hand-written distillations of patterns observed while running the
//! analyzer against real Rust OSS targets (cloned read-only to
//! `/tmp/oss-trials-2`, never vendored here):
//!
//! - `oss2-repro-bare-reexport` (distilled from `clap_builder`, 205 markers
//!   in the wave-2 trial): the idiomatic bare-relative re-export form
//!   (`pub use leaf::Tool;` inside `mid.rs`, as in
//!   `clap_builder/src/builder/mod.rs`: `pub use action::ArgAction;`,
//!   `pub use range::ValueRange;`, ...) stores a crate-head-less target, so
//!   both the re-export itself and consumers importing through the parent
//!   (`use crate::mid::Tool;`, as in `builder/arg.rs`) misfire as
//!   `undeclared-external`. The paths are ordinary, fully buildable
//!   intra-crate imports: the markers are false-positive noise (fail-closed,
//!   never silent). KNOWN BUG; the test is `#[ignore]`d until the follow-up
//!   issue lands a fix.
//! - `oss2-repro-self-import` (distilled from `anyhow`, `src/lib.rs:286`
//!   `pub use anyhow as format_err;`): a crate aliasing itself is a
//!   self-import, not a dependency cycle between modules — the edge never
//!   leaves the crate, so there is no ordering problem. Reporting
//!   `AA-RS-011` (error severity) here is a false positive. KNOWN BUG; the
//!   test is `#[ignore]`d until the follow-up issue lands a fix.
//! - `oss2-repro-build-script` (distilled from `anyhow`'s `build.rs`):
//!   build-script presence is fail-closed (`AA-RS-008` `build-script`,
//!   warning by default, error under `--strict`). Pins the true behavior.
//!
//! Black-box style like `tests/compat.rs` and `tests/oss_repro.rs`: only
//! `std`, drives the real CLI binary, stages each fixture via a temp-dir
//! copy so the committed fixtures are never mutated. Also runs with plain
//! `rustc --test`:
//!
//! ```sh
//! COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/oss2_repro.rs -o /tmp/oss2_repro && /tmp/oss2_repro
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
    let mut dir = std::env::current_dir().expect("oss2_repro: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("oss2_repro: cannot locate repository root (set COMPAT_REPO_ROOT)");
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
            .map_err(|error| format!("oss2_repro: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("oss2_repro: `cargo build -p cargo-architecture` failed".to_string());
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
                "oss2_repro: built binary missing at {}",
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
    args.extend(extra.iter().map(|item| (*item).to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("oss2_repro: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-oss2repro-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("oss2_repro: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("oss2_repro: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("oss2_repro: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("oss2_repro: fixture is readable") {
        let entry = entry.expect("oss2_repro: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("oss2_repro: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("oss2_repro: file copy works");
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
        "oss2_repro: staged fixture has a manifest"
    );
    assert!(
        contract.is_file(),
        "oss2_repro: staged fixture has a contract"
    );
    (dir, manifest, contract)
}

/// clap_builder pattern: bare-relative `pub use leaf::Tool;` plus a consumer
/// importing through the parent (`use crate::mid::Tool;`) are ordinary
/// buildable intra-crate paths and must not read as external crates.
///
/// KNOWN BUG (false-positive `undeclared-external` markers, follow-up
/// issue): currently both lines misfire, so this test FAILS. Kept
/// `#[ignore]`d so the suite stays green while the repro stays committed
/// and runnable via `cargo test -- --ignored` (or the `rustc --test`
/// runner below).
#[test]
#[ignore = "bare-relative re-export targets lose the crate head and misfire as undeclared-external"]
fn oss2_bare_relative_reexport_is_internal() {
    let (_dir, manifest, contract) = stage_fixture("oss2-repro-bare-reexport", "bare");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 0, "no error-severity findings expected: {stdout}");
    assert!(
        !stdout.contains("undeclared-external"),
        "intra-crate re-export must not read as external: {stdout}"
    );
}

/// anyhow pattern: `pub use fx_self as legacy_name;` (as
/// `pub use anyhow as format_err;`) never leaves the crate, so it is not a
/// module dependency cycle.
///
/// KNOWN BUG (false-positive `AA-RS-011` self-cycle, error severity,
/// follow-up issue): currently the check exits 1, so this test FAILS. Kept
/// `#[ignore]`d so the suite stays green while the repro stays committed
/// and runnable via `cargo test -- --ignored` (or the `rustc --test`
/// runner below).
#[test]
#[ignore = "self-import alias misfires as AA-RS-011 module cycle (fail-open-looking error)"]
fn oss2_self_import_is_not_a_module_cycle() {
    let (_dir, manifest, contract) = stage_fixture("oss2-repro-self-import", "selfimport");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 0, "self-import is not a cycle: {stdout}");
    assert!(
        !stdout.contains("\"rule_id\": \"AA-RS-011\""),
        "no cycle finding for a self-import: {stdout}"
    );
}

/// anyhow pattern: a `build.rs` means generated code may exist out of tree,
/// so the crate carries a fail-closed `build-script` marker — warning by
/// default (exit 0), error under `--strict` (exit 2).
#[test]
fn oss2_build_script_presence_is_fail_closed() {
    let (_dir, manifest, contract) = stage_fixture("oss2-repro-build-script", "build");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 0, "gaps warn but do not fail by default: {stdout}");
    assert!(
        stdout.contains("\"precision\": \"UNSUPPORTED\"") || stdout.contains("build-script"),
        "build-script gap is reported: {stdout}"
    );
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(strict_code, 2, "strict is fail-closed: {strict_out}");
    assert!(
        strict_out.contains("\"rule_id\": \"AA-RS-008\""),
        "strict surfaces AA-RS-008: {strict_out}"
    );
}

/// Trial method: JSON output is byte-identical across runs (apart from
/// timing), so per-target finding counts in `docs/oss-trials.md` are
/// reproducible.
#[test]
fn oss2_json_output_is_deterministic() {
    let (_dir, manifest, contract) = stage_fixture("oss2-repro-bare-reexport", "determ");
    let (_, first, _) = run_cli(&manifest, &contract, &[]);
    let (_, second, _) = run_cli(&manifest, &contract, &[]);
    assert_eq!(first, second, "JSON output is byte-deterministic");
}
