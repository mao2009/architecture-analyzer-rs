//! Precision suite: fail-closed negatives for name-resolution precision.
//!
//! Lane R3/d scope (GitHub issue #19): every newly modeled construct in
//! `rust_analysis.rs` gets a negative test proving it is non-clean
//! (`UNRESOLVED` marker or a finding, never a silent pass):
//!
//! - banned API reached through a four-hop `pub use` chain, with and without
//!   an alias hop (must still report AA-RS-003);
//! - an alias shadowed by a same-named local binding (`shadowed-alias`
//!   marker, while the ban through the alias is still caught);
//! - a banned API smuggled through a glob re-export (`glob-reexport`
//!   marker, never silently attributed);
//! - a `use` of an undeclared external crate (`undeclared-external`), with
//!   table-form dependency headers (`[dependencies.my-dep]`,
//!   `[target.'cfg(..)'.dependencies.foo]`, `[workspace.dependencies.bar]`)
//!   proving no false positives, and an unreadable manifest failing closed
//!   (unit-tested in `rust_analysis`, since the CLI cannot reach `cargo
//!   metadata` with an unreadable member manifest);
//! - a declared non-inline `mod` with no file on disk
//!   (`missing-module-file`, never silently clean);
//! - generated-code gaps: `build.rs`, `include!`, macro definitions and
//!   invocations (`build-script`, `include-macro`, `macro-expansion`);
//! - module-cycle accuracy and determinism (checked ONLY here, not in any
//!   other test file).
//!
//! Black-box style on purpose: this file uses only `std` and drives the
//! real `cargo-architecture` CLI, so it also runs with `rustc --test`
//! outside of a Cargo target graph:
//!
//! ```sh
//! PRECISION_REPO_ROOT=$PWD rustc --edition 2021 --test tests/precision.rs -o /tmp/precision && /tmp/precision
//! ```
//!
//! Fixture workspaces under `tests/fixtures/precision-{chain,gaps,cycle,missing}`
//! are lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and are copied to a
//! temp dir before every run so the committed fixtures are never mutated.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    if let Ok(root) = std::env::var("PRECISION_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    // Fallback: walk up from the current directory to the workspace marker.
    let mut dir = std::env::current_dir().expect("precision: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("precision: cannot locate repository root (set PRECISION_REPO_ROOT)");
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
            .map_err(|error| format!("precision: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("precision: `cargo build -p cargo-architecture` failed".to_string());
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
                "precision: built binary missing at {}",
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
        .expect("precision: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-precision-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("precision: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("precision: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(&dst).expect("precision: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("precision: fixture is readable") {
        let entry = entry.expect("precision: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("precision: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("precision: file copy works");
        }
    }
}

fn stage_fixture(name: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = unique_temp_dir(tag);
    copy_dir(&repo_root().join("tests").join("fixtures").join(name), &dir);
    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    assert!(manifest.is_file(), "precision: staged fixture has a manifest");
    assert!(contract.is_file(), "precision: staged fixture has a contract");
    (dir, manifest, contract)
}

/// Count non-overlapping occurrences of `needle` in `haystack`.
fn count_occurrences(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

#[test]
fn ban_survives_four_hop_reexport_chain() {
    let (_dir, manifest, contract) = stage_fixture("precision-chain", "chain");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "ban through a four-hop re-export chain must fail the check: {stdout}"
    );
    // Two `use` statements (direct + alias hop), both resolved to the banned
    // origin, plus the call through the alias: at least three findings.
    let hits = count_occurrences(&stdout, "AA-RS-003");
    assert!(
        hits >= 3,
        "expected >= 3 banned-API findings (2 uses + alias call), got {hits}: {stdout}"
    );
    assert!(
        stdout.contains("std::env::set_var"),
        "findings must name the resolved banned origin: {stdout}"
    );
}

#[test]
fn ban_survives_alias_hop_at_call_site() {
    let (_dir, manifest, contract) = stage_fixture("precision-chain", "chain-alias");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "alias-hop ban must fail the check: {stdout}");
    // The call `trigger(...)` resolves through the alias AND the `l2` chain
    // to `std::env::set_var`: a call-site finding carries a column number,
    // while `use`-statement evidence is recorded with column 0.
    assert!(
        stdout.contains("reference to 'std::env::set_var'"),
        "call-site finding must reference the resolved origin: {stdout}"
    );
    assert!(
        stdout.contains("\"column\""),
        "call-site findings carry columns: {stdout}"
    );
}

#[test]
fn shadowed_alias_is_flagged_but_ban_still_caught() {
    let (_dir, manifest, contract) = stage_fixture("precision-gaps", "shadow");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "shadow-fixture ban must fail the check: {stdout}");
    // The alias rewrite is kept (fail-closed for bans) ...
    assert!(
        stdout.contains("AA-RS-003") && stdout.contains("std::env::set_var"),
        "ban through the shadowed alias must still be caught: {stdout}"
    );
    // ... and the possible misattribution is flagged, never silent.
    assert!(
        stdout.contains("shadowed-alias"),
        "shadowed alias must emit a gap marker: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the shadow gap: {strict_out}"
    );
    assert!(
        strict_out.contains("shadowed-alias"),
        "shadow marker must survive in strict mode: {strict_out}"
    );
}

#[test]
fn glob_reexport_use_is_unresolved_never_clean() {
    let (_dir, manifest, contract) = stage_fixture("precision-gaps", "globre");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    // The fixture has other violations, so the exit code is 1; the point is
    // the glob-re-export use is never silently attributed as clean.
    assert_ne!(code, 0, "fixture must be non-clean: {stdout}");
    assert!(
        stdout.contains("glob-reexport"),
        "use through a glob re-export must emit a gap marker: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the glob-re-export gap: {strict_out}"
    );
    assert!(
        strict_out.contains("glob-reexport"),
        "glob-reexport marker must survive in strict mode: {strict_out}"
    );
}

#[test]
fn undeclared_external_use_is_unresolved() {
    let (_dir, manifest, contract) = stage_fixture("precision-gaps", "undecl");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_ne!(code, 0, "fixture must be non-clean: {stdout}");
    assert!(
        stdout.contains("undeclared-external") && stdout.contains("phantom_dep"),
        "use of an undeclared external crate must be flagged: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the undeclared-external gap: {strict_out}"
    );
}

#[test]
fn table_form_deps_are_declared_no_false_positive() {
    // `fx_gre` uses `my_dep` (`[dependencies.my-dep]`), `tdep`
    // (`[target.'cfg(..)'.dependencies.tdep]`), and `wdep`
    // (`[workspace.dependencies.wdep]`, inherited): every table form must
    // resolve as declared, so the only `undeclared-external` marker in the
    // whole workspace is the genuinely undeclared `phantom_dep`.
    let (_dir, manifest, contract) = stage_fixture("precision-gaps", "tableform");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_ne!(code, 0, "fixture must be non-clean: {stdout}");
    assert!(
        stdout.contains("phantom_dep") && stdout.contains("undeclared-external"),
        "genuinely undeclared crate must still be flagged: {stdout}"
    );
    let hits = count_occurrences(&stdout, "undeclared-external");
    assert_eq!(
        hits, 1,
        "exactly one undeclared-external marker (phantom_dep); table-form deps must not misfire: {stdout}"
    );
    assert!(
        !stdout.contains("my_dep") && !stdout.contains("tdep") && !stdout.contains("wdep"),
        "table-form dependency names must not appear in any diagnostic: {stdout}"
    );
}

#[test]
fn missing_module_file_is_flagged_never_silent() {
    // `fx_missing` declares a non-inline `mod foo;` with no `foo.rs` or
    // `foo/mod.rs` on disk: the body was never analyzed, so the check must
    // be non-clean with a `missing-module-file` marker, never a silent pass.
    let (_dir, manifest, contract) = stage_fixture("precision-missing", "missing");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert!(
        stdout.contains("missing-module-file") && stdout.contains("fx_missing::foo"),
        "missing module file must emit a gap marker, never silence (exit {code}): {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the missing-module-file gap: {strict_out}"
    );
    assert!(
        strict_out.contains("missing-module-file"),
        "missing-module-file marker must survive in strict mode: {strict_out}"
    );
}

#[test]
fn generated_code_gaps_are_inventoried() {
    let (_dir, manifest, contract) = stage_fixture("precision-gaps", "gen");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_ne!(code, 0, "fixture must be non-clean: {stdout}");
    for reason in ["build-script", "include-macro", "macro-expansion"] {
        assert!(
            stdout.contains(reason),
            "generated-code gap `{reason}` must be inventoried: {stdout}"
        );
    }
    // The `unsafe fn` hidden inside `macro_rules!` is invisible to the unsafe
    // rule (macro bodies are not expanded); the gap marker is what keeps this
    // non-clean instead of a silent unsafe pass.
    assert!(
        stdout.contains("macro-expansion"),
        "macro-hidden code must stay flagged: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on generated-code gaps: {strict_out}"
    );
    assert!(
        strict_out.contains("build-script")
            && strict_out.contains("include-macro")
            && strict_out.contains("macro-expansion"),
        "all gap markers must survive in strict mode: {strict_out}"
    );
}

#[test]
fn module_cycles_are_reported_accurately() {
    let (_dir, manifest, contract) = stage_fixture("precision-cycle", "cycle");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "module cycles must fail the check: {stdout}");
    let cycles = count_occurrences(&stdout, "AA-RS-011");
    assert_eq!(
        cycles, 2,
        "expected exactly 2 cycle findings (a<->b pair + selfish loop): {stdout}"
    );
    assert!(
        stdout.contains("module dependency cycle detected: fx_cyc::a -> fx_cyc::b -> fx_cyc::a"),
        "two-node cycle must list exact members in order: {stdout}"
    );
    assert!(
        stdout.contains("fx_cyc::selfish -> fx_cyc::selfish"),
        "self-loop must be reported with the exact member: {stdout}"
    );
    assert!(
        !stdout.contains("fx_cyc::lone"),
        "bystander module must not be implicated in any cycle: {stdout}"
    );
}

#[test]
fn cycle_output_is_deterministic_across_runs_and_checkouts() {
    let (first_dir, first_manifest, first_contract) =
        stage_fixture("precision-cycle", "cycle-first");
    let (second_dir, second_manifest, second_contract) =
        stage_fixture("precision-cycle", "cycle-second");
    let (first_code, first_out, _) =
        run_cli(&first_manifest, &first_contract, &["--format", "json"]);
    let (repeat_code, repeat_out, _) =
        run_cli(&first_manifest, &first_contract, &["--format", "json"]);
    let (second_code, second_out, _) =
        run_cli(&second_manifest, &second_contract, &["--format", "json"]);
    assert_eq!(first_code, repeat_code, "verdict must be stable across runs");
    assert_eq!(first_out, repeat_out, "output must be byte-identical across runs");
    assert_eq!(first_code, second_code, "verdict must not depend on checkout path");
    assert_eq!(
        first_out, second_out,
        "output must be byte-identical across checkouts"
    );
    assert!(
        !first_out.contains(first_dir.to_string_lossy().as_ref()),
        "absolute checkout path leaked: {first_out}"
    );
    assert!(
        !first_out.contains(second_dir.to_string_lossy().as_ref()),
        "absolute checkout path leaked: {first_out}"
    );
}
