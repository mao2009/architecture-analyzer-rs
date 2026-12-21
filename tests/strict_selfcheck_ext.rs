//! Strict self-check extension: R5 lane-A investigation (GitHub issue #44,
//! AA-R5-05) of the five residual `cfg-gated` AA-RS-008 findings.
//!
//! The residuals are all `#[cfg(test)]` unit-test-module gates
//! (`diagnostic.rs`, `rules.rs`, `rust_analysis.rs`, contract `lib.rs`
//! twice). This suite proves, per finding shape, that:
//!
//! - the gated code is ANALYZED AS WRITTEN in every impact dimension
//!   (module declarations, `use` edges, banned-API call/type paths,
//!   `unsafe` items, macro invocations) — a blanket `#[cfg(test)]`
//!   exclusion would silence real findings, so it is prohibited and
//!   guarded against here;
//! - the gate itself stays UNRESOLVED (fail-closed, strict exit 2) because
//!   single-target cfg knowledge (`rustc --print cfg`, `Cargo.toml`
//!   features) is never all-config proof — including for "known" cfgs
//!   like `test` and `target_os`.
//!
//! Black-box style, mirroring `tests/strict_selfcheck.rs` and
//! `tests/precision_ext.rs`: only `std`, drives the real CLI, fixtures
//! under `tests/fixtures/strict-*` (lockfile-free, copied to a temp dir
//! per run):
//!
//! ```sh
//! STRICT_SELFCHECK_EXT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/strict_selfcheck_ext.rs -o /tmp/strict_selfcheck_ext && /tmp/strict_selfcheck_ext
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    for key in [
        "STRICT_SELFCHECK_EXT_REPO_ROOT",
        "STRICT_SELFCHECK_REPO_ROOT",
        "PRECISION_REPO_ROOT",
    ] {
        if let Ok(root) = std::env::var(key) {
            if !root.is_empty() {
                return PathBuf::from(root);
            }
        }
    }
    let mut dir = std::env::current_dir().expect("strict_selfcheck_ext: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!(
                "strict_selfcheck_ext: cannot locate repository root (set STRICT_SELFCHECK_EXT_REPO_ROOT)"
            );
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
            .map_err(|error| format!("strict_selfcheck_ext: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("strict_selfcheck_ext: `cargo build -p cargo-architecture` failed".to_string());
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
                "strict_selfcheck_ext: built binary missing at {}",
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
    ];
    args.extend(extra.iter().map(|item| item.to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("strict_selfcheck_ext: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-strict-ext-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("strict_selfcheck_ext: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("strict_selfcheck_ext: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("strict_selfcheck_ext: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("strict_selfcheck_ext: fixture is readable") {
        let entry = entry.expect("strict_selfcheck_ext: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry
            .file_type()
            .expect("strict_selfcheck_ext: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("strict_selfcheck_ext: file copy works");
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
        "strict_selfcheck_ext: staged fixture {name} has a manifest"
    );
    assert!(
        contract.is_file(),
        "strict_selfcheck_ext: staged fixture {name} has a contract"
    );
    (dir, manifest, contract)
}

fn count_occurrences(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

// --- Fixture 1: `#[cfg(test)]` unit-test-module shape (mirrors the five
// --- self-check residuals). The gate is flagged AND every dimension inside
// --- is analyzed as written.

#[test]
fn cfg_test_module_is_flagged_but_fully_analyzed() {
    // R5-A finding shape: a `#[cfg(test)] mod tests` gate. The gate emits
    // exactly one `cfg-gated` marker (fail-closed), while the gated body
    // is analyzed in all five dimensions:
    // - module declarations: the gated `mod extra` (no file on disk) is
    //   seen via `missing-module-file` (fail-closed, never silent);
    // - `use` edges: the testscope->app deny fires on both gated uses
    //   (AA-RS-002 names the recorded paths);
    // - banned API (AA-RS-003 fires for `std::env::set_var` INSIDE the gate);
    // - unsafe (AA-RS-006 fires for the block AND the `unsafe fn` inside);
    // - macro (`macro_rules!` definition + invocation are flagged, never
    //   silently expanded-or-ignored).
    let (_dir, manifest, contract) = stage_fixture("strict-cfg-testmod", "testmod");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "banned API + unsafe inside #[cfg(test)] must fail the check (test code is analyzed, never excluded): {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-003") && stdout.contains("std::env::set_var"),
        "banned API inside the gated test module must fire: {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-006"),
        "unsafe inside the gated test module must fire: {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-002")
            && stdout.contains("fx_testmod::run")
            && stdout.contains("fx_testmod::helper::ping"),
        "use edges inside the gated test module must be recorded (layer deny fires on them): {stdout}"
    );
    assert!(
        stdout.contains("missing-module-file") && stdout.contains("fx_testmod::tests::extra"),
        "gated mod declaration with no file must be seen (never silent): {stdout}"
    );
    assert!(
        stdout.contains("macro-expansion"),
        "macro definition + invocation inside the gated test module must be flagged: {stdout}"
    );
    let gates = count_occurrences(&stdout, "cfg-gated");
    assert_eq!(
        gates, 1,
        "expected exactly 1 cfg-gated marker (the #[cfg(test)] module gate; #[test] helpers are not gates): {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the residual gate: {strict_out}"
    );
}

// --- Fixture 2: known-cfg vs complete-analysis. `test`, `target_os`, and
// --- `feature` predicates are all recorded as gates; knowing any one
// --- predicate's value on this host is never all-config proof.

#[test]
fn known_cfg_predicates_stay_fail_closed() {
    // `#[cfg(test)]`, `#[cfg(target_os)]`, `#[cfg(feature)]` are all
    // "known" predicates (rustc-defined or manifest-declared), yet every
    // site still emits `cfg-gated`: the engine never evaluates predicates
    // against single-target info. `#[cfg_attr(test, allow(..))]` carries
    // no layout effect and emits no marker; `#[cfg_attr(test, path = ..)]`
    // is layout-affecting (`cfg-gated` + `path-attribute`).
    let (_dir, manifest, contract) = stage_fixture("strict-cfg-known", "known");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 0,
        "warnings-only known-cfg fixture must pass default check: {stdout}"
    );
    let gates = count_occurrences(&stdout, "cfg-gated");
    assert_eq!(
        gates, 4,
        "expected exactly 4 cfg-gated markers (test + target_os + feature + cfg_attr(path)): {stdout}"
    );
    assert!(
        stdout.contains("path-attribute"),
        "cfg_attr(test, path = ..) must carry the layout marker: {stdout}"
    );
    assert!(
        !stdout.contains("test_linted"),
        "allow-only cfg_attr must emit no marker: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed even on known predicates: {strict_out}"
    );
}

#[test]
fn single_target_cfg_knowledge_is_not_all_config_proof() {
    // The host toolchain knows `test` is unset outside the test profile
    // (`rustc --print cfg` has no `test` line), yet the `#[cfg(test)]`
    // gate in `strict-cfg-known` stays unresolved: one target's cfg set
    // says nothing about the test-profile, feature-universe, or
    // cross-target builds. Evaluating the gate from this output would be
    // single-target reasoning — explicitly prohibited as all-config proof.
    let output = Command::new("rustc")
        .args(["--print", "cfg"])
        .output()
        .expect("strict_selfcheck_ext: `rustc --print cfg` runs");
    assert!(
        output.status.success(),
        "strict_selfcheck_ext: `rustc --print cfg` must succeed"
    );
    let cfgs = String::from_utf8_lossy(&output.stdout).into_owned();
    let test_lines: Vec<&str> = cfgs
        .lines()
        .filter(|line| line.trim() == "test")
        .collect();
    assert!(
        test_lines.is_empty(),
        "host cfg must not set `test` outside the test profile (else this probe is void): {cfgs}"
    );
    let (_dir, manifest, contract) = stage_fixture("strict-cfg-known", "knownproof");
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "even though this host provably has `test` unset, the gate stays unresolved (single-target != all-config): {strict_out}"
    );
}

// --- Repo premise lock: the residuals are exactly the inventoried
// --- `#[cfg(test)]` gates. If any lane resolves, adds, or moves one, this
// --- fails and forces re-investigation (never silent).

#[test]
fn repo_strict_residuals_are_exactly_the_inventoried_cfg_test_gates() {
    let root = repo_root();
    let output = Command::new(binary())
        .args([
            "check",
            "--manifest-path",
            &root.join("Cargo.toml").to_string_lossy().into_owned(),
            "--contract",
            &root
                .join("architecture.contract.json")
                .to_string_lossy()
                .into_owned(),
            "--strict",
            "--format",
            "json",
        ])
        .output()
        .expect("strict_selfcheck_ext: CLI binary runs on repo root");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert_eq!(
        code, 2,
        "repo strict self-check must stay fail-closed (exit 2) while residuals remain: {stdout}"
    );
    let gate_hits = count_occurrences(&stdout, "cfg-gated");
    assert_eq!(
        gate_hits, 7,
        "expected exactly the 7 inventoried cfg-gated residuals: {stdout}"
    );
    for file in [
        "crates/architecture-analyzer/src/diagnostic.rs",
        "crates/architecture-analyzer/src/rules.rs",
        "crates/architecture-analyzer/src/rust_analysis.rs",
        "crates/architecture-analyzer/src/report.rs",
        "crates/architecture-contract/src/lib.rs",
        "crates/architecture-contract/src/sha256.rs",
    ] {
        assert!(
            stdout.contains(file),
            "inventoried residual site must still report: {file}: {stdout}"
        );
    }
    let contract_hits = count_occurrences(
        &stdout,
        "crates/architecture-contract/src/lib.rs",
    );
    assert_eq!(
        contract_hits, 2,
        "contract lib.rs carries two gates (tests + lane_d_tests): {stdout}"
    );
    assert!(
        !stdout.contains("macro-expansion"),
        "R4/b eliminated the json! macro gaps; none may reappear: {stdout}"
    );
}
