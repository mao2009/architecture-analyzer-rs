//! Precision-extended suite: honest SUPPORTED / PARTIALLY / UNRESOLVED /
//! UNSUPPORTED labels for constructs beyond `tests/precision.rs`.
//!
//! Lane R4/d scope (GitHub issue #33): every label below is backed by a
//! CLI assertion in this file (plus unit tests in
//! `crates/architecture-contract` for glob boundaries). No blanket
//! SUPPORTED claims: anything the engine cannot see stays non-clean
//! (`UNRESOLVED`/`UNSUPPORTED` marker or a real finding, never a silent
//! pass), and `--strict` turns every gap into exit 2.
//!
//! Matrix (fixture -> label, all verified against the Lane implementation):
//!
//! - `precision-ext-modules`
//!   - nested + inline modules: SUPPORTED (mod declarations resolve;
//!     proven by AA-RS-002 firing through them, not by absence).
//!   - use-trees incl. nested groups: SUPPORTED (both `ItemA` and
//!     `nested::{ItemB}` resolve to distinct findings).
//!   - scoped alias (`use ... as ...`): SUPPORTED (ban fires through the
//!     alias); shadowing stays PARTIALLY (module-granular
//!     `shadowed-alias`, covered by `tests/precision.rs`).
//!   - single-hop `pub use` re-export: SUPPORTED (written path AND resolved
//!     origin are both recorded; the origin edge fires).
//!   - `#[path]` layout override: PARTIALLY (declaration recorded +
//!     `path-attribute` marker, never silent; layout not followed).
//!   - internal glob (`crate::*`): SUPPORTED (stays internal, no marker, no
//!     false violation through the layer split).
//!   - external glob (`std::*`): UNRESOLVED (`glob-import` marker, strict 2).
//! - `precision-ext-macros`
//!   - benign macros (`format!`, `vec!`, `assert!`, ...): SUPPORTED (no
//!     marker; provably dependency-free by list in `rust_analysis.rs`).
//!   - non-benign macro call + `macro_rules!` definition: UNRESOLVED
//!     (`macro-expansion` marker each; bodies never expanded).
//!   - `include!`: UNSUPPORTED (`include-macro` marker with UNSUPPORTED
//!     precision; out-of-tree code is never analyzed).
//!   - `build.rs`: UNRESOLVED (`build-script` marker).
//!   - `unsafe` hidden in a macro body: invisible to the unsafe rule
//!     (UNSUPPORTED expansion); the `macro-expansion` marker is what keeps
//!     the fixture non-clean instead of a silent unsafe pass.
//! - `precision-ext-cfg`
//!   - `#[cfg]`-gated items: PARTIALLY (flagged `cfg-gated` AND analyzed as
//!     written: the ban inside the gated fn still fires; gating itself is
//!     never resolved, strict 2).
//!   - `#[cfg_attr(.., path = ..)]`: PARTIALLY (both `cfg-gated` and
//!     `path-attribute`; the condition is not evaluated).
//!   - derive-only `#[cfg_attr]`: SUPPORTED (not gating, no marker).
//! - `precision-ext-deps`
//!   - normal / dev / build edges: SUPPORTED (recorded with `kind`;
//!     dev/build report at most as warnings by rule design).
//!   - renamed / workspace-inherited / featured / optional edges:
//!     SUPPORTED (recorded with `extern_name`, `features`, `optional`).
//!   - target-conditional deps: PARTIALLY (`target_specific` recorded,
//!     gating itself not flagged; dependency presence is unconditional).
//!   - proc-macro dependency edge: SUPPORTED (recorded as a normal edge);
//!     proc-macro expansion: UNSUPPORTED (call-site `macro-expansion`
//!     marker; `use proc_macro::...` inside the derive crate is
//!     UNRESOLVED `undeclared-external` because the implicit crate is not
//!     a manifest key).
//!
//! Black-box style (this file uses only `std` and drives the real CLI, so it
//! also runs with `rustc --test` outside of a Cargo target graph):
//!
//! ```sh
//! PRECISION_EXT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/precision_ext.rs -o /tmp/precision_ext && /tmp/precision_ext
//! ```
//!
//! Fixture workspaces under `tests/fixtures/precision-ext-*` are
//! lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and are copied to a
//! temp dir before every run so the committed fixtures are never mutated.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    for key in [
        "PRECISION_EXT_REPO_ROOT",
        "PRECISION_REPO_ROOT",
        "COMPAT_REPO_ROOT",
    ] {
        if let Ok(root) = std::env::var(key) {
            if !root.is_empty() {
                return PathBuf::from(root);
            }
        }
    }
    // Fallback: walk up from the current directory to the workspace marker.
    let mut dir = std::env::current_dir().expect("precision_ext: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("precision_ext: cannot locate repository root (set PRECISION_EXT_REPO_ROOT)");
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
            .map_err(|error| format!("precision_ext: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("precision_ext: `cargo build -p cargo-architecture` failed".to_string());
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
                "precision_ext: built binary missing at {}",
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
        .expect("precision_ext: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_graph(manifest: &Path, contract: &Path, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "graph".to_string(),
        "--manifest-path".to_string(),
        manifest.to_string_lossy().into_owned(),
        "--contract".to_string(),
        contract.to_string_lossy().into_owned(),
    ];
    args.extend(extra.iter().map(|item| item.to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("precision_ext: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-precision-ext-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("precision_ext: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("precision_ext: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(&dst).expect("precision_ext: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("precision_ext: fixture is readable") {
        let entry = entry.expect("precision_ext: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry
            .file_type()
            .expect("precision_ext: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("precision_ext: file copy works");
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
        "precision_ext: staged fixture has a manifest"
    );
    assert!(
        contract.is_file(),
        "precision_ext: staged fixture has a contract"
    );
    (dir, manifest, contract)
}

/// Count non-overlapping occurrences of `needle` in `haystack`.
fn count_occurrences(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

// --- precision-ext-modules: SUPPORTED layout/alias/re-export/use-trees,
// --- PARTIALLY #[path], UNRESOLVED external glob.

#[test]
fn nested_inline_and_use_tree_resolve_to_layer_findings() {
    // SUPPORTED: nested + inline modules and nested-group use-trees resolve.
    // Proof is positive (AA-RS-002 fires through them across the tests-only
    // app->inner layer split), not mere absence of markers.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-modules", "modules");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "layer split must fail the check: {stdout}");
    let module_hits = count_occurrences(&stdout, "AA-RS-002");
    assert_eq!(
        module_hits, 4,
        "expected exactly 4 module findings (re-export origin x2 + use-tree x2): {stdout}"
    );
    // Re-export origin edge: the `pub use` target, not just the written path.
    assert!(
        stdout.contains("fx_mods::reexp") && stdout.contains("fx_mods::origin::Thing"),
        "re-export must record the resolved origin alongside the written path: {stdout}"
    );
    // Nested-group use-tree: both the direct and the doubly-nested name.
    assert!(
        stdout.contains("fx_mods::inline_outer::inline_inner::ItemA"),
        "use-tree head must resolve: {stdout}"
    );
    assert!(
        stdout.contains("fx_mods::inline_outer::inline_inner::nested::ItemB"),
        "nested-group use-tree must resolve: {stdout}"
    );
}

#[test]
fn alias_rewrite_stays_ban_catchable() {
    // SUPPORTED: `use std::env as env_alias` rewrites the call so the ban
    // fires through the alias (indirection is never a ban bypass).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-modules", "alias");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "alias-hop ban must fail the check: {stdout}");
    assert!(
        stdout.contains("AA-RS-003") && stdout.contains("std::env::var"),
        "ban must fire through the scoped alias: {stdout}"
    );
}

#[test]
fn internal_glob_stays_internal_external_glob_is_unresolved() {
    // Internal `crate::*` glob: SUPPORTED (no marker, and no false
    // app->inner violation for `glob_user` despite the layer split).
    // External `std::*` glob: UNRESOLVED (`glob-import`, strict 2).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-modules", "globs");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "layer-split violations must fail the check: {stdout}"
    );
    assert!(
        !stdout.contains("fx_mods::glob_user"),
        "internal glob must not implicate its user in a layer violation: {stdout}"
    );
    assert!(
        stdout.contains("glob-import"),
        "external glob must emit a gap marker, never silence: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the external-glob gap: {strict_out}"
    );
    assert!(
        strict_out.contains("glob-import"),
        "glob-import marker must survive in strict mode: {strict_out}"
    );
}

#[test]
fn path_attribute_is_recorded_with_marker_never_silent() {
    // PARTIALLY: the `#[path]` declaration is recorded (no
    // `missing-module-file` for it) but flagged `path-attribute`; the
    // layout itself is not followed.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-modules", "pathattr");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "layer-split violations must fail the check: {stdout}"
    );
    assert!(
        stdout.contains("path-attribute") && stdout.contains("fx_mods::routed"),
        "path-attribute marker must name the routed module: {stdout}"
    );
    assert!(
        !stdout.contains("missing-module-file"),
        "a #[path] module must not also report missing-module-file: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on the path-attribute gap: {strict_out}"
    );
}

// --- precision-ext-macros: SUPPORTED benign, UNRESOLVED macro-expansion,
// --- UNSUPPORTED include!, UNRESOLVED build-script.

#[test]
fn benign_macros_emit_no_markers() {
    // SUPPORTED: `format!` / `vec!` / `assert!` are provably
    // dependency-free (benign list in `rust_analysis.rs`) and emit nothing.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-macros", "benign");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    // Gaps elsewhere in this fixture are warnings-only, so the default
    // check passes (exit 0); the assertion target is marker absence.
    assert_eq!(
        code, 0,
        "warnings-only fixture must pass default check: {stdout}"
    );
    for name in ["format!", "vec!", "assert!"] {
        assert!(
            !stdout.contains(&format!("macro invocation `{name}`")),
            "benign macro {name} must emit no marker: {stdout}"
        );
    }
}

#[test]
fn macro_calls_and_definitions_are_unresolved() {
    // UNRESOLVED: a non-benign call and the `macro_rules!` definition each
    // emit `macro-expansion` (bodies are never expanded).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-macros", "macrocall");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 0,
        "warnings-only fixture must pass default check: {stdout}"
    );
    assert!(
        stdout.contains("macro invocation `unexpanded_widget!` is not expanded"),
        "non-benign call must be inventoried: {stdout}"
    );
    assert!(
        stdout.contains("macro invocation `macro_rules!` is not expanded"),
        "macro definition must be inventoried: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on macro gaps: {strict_out}"
    );
}

#[test]
fn include_is_unsupported_and_build_script_is_unresolved() {
    // `include!`: UNSUPPORTED precision (out-of-tree code, never analyzed).
    // `build.rs`: UNRESOLVED `build-script` (generated code out of scope).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-macros", "include");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 0,
        "warnings-only fixture must pass default check: {stdout}"
    );
    assert!(
        stdout.contains("include-macro") && stdout.contains("\"precision\": \"UNSUPPORTED\""),
        "include! must be UNSUPPORTED, never silent: {stdout}"
    );
    assert!(
        stdout.contains("build-script"),
        "build.rs must be inventoried: {stdout}"
    );
}

#[test]
fn unsafe_hidden_in_macro_body_is_not_falsely_clean() {
    // The `unsafe fn` inside `macro_rules!` is invisible to the unsafe rule
    // (expansion is UNSUPPORTED): no AA-RS-006 may fire for it, and the
    // `macro-expansion` marker is what keeps the file non-clean instead of
    // a silent unsafe pass.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-macros", "macrounsafe");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 0,
        "warnings-only fixture must pass default check: {stdout}"
    );
    assert!(
        !stdout.contains("AA-RS-006"),
        "macro-hidden unsafe must not be reported as an unsafe finding (it was never expanded): {stdout}"
    );
    assert!(
        stdout.contains("macro-expansion"),
        "macro gap marker must keep the file non-clean: {stdout}"
    );
}

// --- precision-ext-cfg: PARTIALLY throughout.

#[test]
fn cfg_gated_items_are_flagged_but_still_analyzed() {
    // PARTIALLY: `#[cfg]` gates are flagged (never resolved) while the
    // gated item is still analyzed as written: the ban inside `gated_fn`
    // fires alongside its `cfg-gated` marker.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-cfg", "cfg");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "ban inside the gated fn must fail the check: {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-003") && stdout.contains("std::env::set_var"),
        "gated item must still be analyzed: {stdout}"
    );
    let gates = count_occurrences(&stdout, "cfg-gated");
    assert_eq!(
        gates, 3,
        "expected exactly 3 cfg-gated markers (2 x #[cfg] + cfg_attr(path)): {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on cfg gaps: {strict_out}"
    );
}

#[test]
fn cfg_attr_path_is_layout_affecting_derive_only_is_not() {
    // PARTIALLY: `#[cfg_attr(.., path = ..)]` carries both `cfg-gated` and
    // `path-attribute` (the condition is not evaluated); a derive-only
    // `#[cfg_attr]` is correctly not gating (no marker near `Plain`).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-cfg", "cfgattr");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "ban inside the gated fn must fail the check: {stdout}"
    );
    assert!(
        stdout.contains("path-attribute") && stdout.contains("fx_cfgext::cfgmod"),
        "layout-override module must be flagged: {stdout}"
    );
    assert!(
        !stdout.contains("Plain"),
        "derive-only cfg_attr must emit no marker: {stdout}"
    );
}

// --- precision-ext-deps: SUPPORTED edges, PARTIALLY target, UNSUPPORTED
// --- proc-macro expansion.

#[test]
fn cargo_kinds_and_features_are_recorded() {
    // SUPPORTED: normal / dev / build kinds, rename, workspace inheritance,
    // features, and optional+target_specific flags are all recorded on the
    // graph (JSON carries the full data, human the same edges).
    let (_dir, manifest, contract) = stage_fixture("precision-ext-deps", "depjus");
    let (code, stdout, _) = run_graph(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 0, "graph must succeed: {stdout}");
    // String-level assertions keep this file dependency-free (`std` only,
    // so it also runs via plain `rustc --test`); the pretty JSON key order
    // is fixed by the serializer, and counts pin the exact edge set.
    for target in [
        "fx_lib",
        "fx_dev",
        "fx_build",
        "fx_target",
        "fx_shared",
        "fx_derive",
    ] {
        assert!(
            stdout.contains(&format!("\"to\": \"{target}\""))
                || stdout.contains(&format!("\"to\":\"{target}\"")),
            "edge to {target} must be recorded: {stdout}"
        );
    }
    assert_eq!(
        count_occurrences(&stdout, "\"kind\": \"dev\""),
        1,
        "exactly one dev edge: {stdout}"
    );
    assert_eq!(
        count_occurrences(&stdout, "\"kind\": \"build\""),
        1,
        "exactly one build edge: {stdout}"
    );
    assert_eq!(
        count_occurrences(&stdout, "\"kind\": \"normal\""),
        4,
        "four normal edges (lib + shared + derive + target): {stdout}"
    );
    assert!(
        stdout.contains("\"power\""),
        "requested features must be recorded: {stdout}"
    );
    // Target-conditional dep: PARTIALLY (recorded with flags, gating itself
    // is not flagged; presence is unconditional in the graph).
    assert_eq!(
        count_occurrences(&stdout, "\"target_specific\": true"),
        1,
        "exactly one target-specific edge: {stdout}"
    );
    assert_eq!(
        count_occurrences(&stdout, "\"optional\": true"),
        1,
        "exactly one optional edge: {stdout}"
    );
}

#[test]
fn proc_macro_expansion_is_unsupported_but_never_clean() {
    // UNSUPPORTED expansion: the `dummy!` call site is a `macro-expansion`
    // marker (never expanded). The `use proc_macro::...` inside the derive
    // crate is UNRESOLVED `undeclared-external` (the implicit crate is not
    // a manifest key): fail-closed, never attributed as clean.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-deps", "procmacro");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 0,
        "warnings-only fixture must pass default check: {stdout}"
    );
    assert!(
        stdout.contains("macro invocation `dummy!` is not expanded"),
        "proc-macro call site must be inventoried: {stdout}"
    );
    assert!(
        stdout.contains("undeclared-external") && stdout.contains("proc_macro"),
        "implicit proc_macro use must stay unresolved: {stdout}"
    );
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);
    assert_eq!(
        strict_code, 2,
        "strict mode must fail closed on proc-macro gaps: {strict_out}"
    );
}

// --- glob boundaries at the CLI: invalid contracts never load.

#[test]
fn reversed_range_contract_is_rejected_at_load() {
    // Fail-closed CLI proof for the contract-model gate: a `[z-a]`-class
    // dead pattern (compiles in glob 0.3, matches nothing) is a load error
    // (exit 2), never a silent empty layer.
    let (_dir, manifest, contract) = stage_fixture("precision-ext-modules", "globload");
    let mut text = std::fs::read_to_string(&contract).expect("precision_ext: contract readable");
    text = text.replace("fx_mods::inline_outer::*", "[z-a]");
    std::fs::write(&contract, text).expect("precision_ext: contract writable");
    let (code, _, stderr) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 2, "dead-pattern contract must fail at load: {stderr}");
    assert!(
        stderr.contains("invalid glob"),
        "load error must name the invalid glob: {stderr}"
    );
}

// --- determinism across runs and checkouts for every new fixture.

#[test]
fn precision_ext_output_is_deterministic_across_runs_and_checkouts() {
    for fixture in [
        "precision-ext-modules",
        "precision-ext-macros",
        "precision-ext-cfg",
        "precision-ext-deps",
    ] {
        let (first_dir, first_manifest, first_contract) = stage_fixture(fixture, "det-first");
        let (second_dir, second_manifest, second_contract) = stage_fixture(fixture, "det-second");
        let (first_code, first_out, _) =
            run_cli(&first_manifest, &first_contract, &["--format", "json"]);
        let (repeat_code, repeat_out, _) =
            run_cli(&first_manifest, &first_contract, &["--format", "json"]);
        let (second_code, second_out, _) =
            run_cli(&second_manifest, &second_contract, &["--format", "json"]);
        assert_eq!(
            first_code, repeat_code,
            "verdict must be stable across runs ({fixture})"
        );
        assert_eq!(
            first_out, repeat_out,
            "output must be byte-identical across runs ({fixture})"
        );
        assert_eq!(
            first_code, second_code,
            "verdict must not depend on checkout path ({fixture})"
        );
        assert_eq!(
            first_out, second_out,
            "output must be byte-identical across checkouts ({fixture})"
        );
        assert!(
            !first_out.contains(first_dir.to_string_lossy().as_ref()),
            "absolute checkout path leaked ({fixture}): {first_out}"
        );
        assert!(
            !first_out.contains(second_dir.to_string_lossy().as_ref()),
            "absolute checkout path leaked ({fixture}): {second_out}"
        );
    }
}
