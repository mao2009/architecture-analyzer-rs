//! AA-R6-03 (issue #53): minimal structural parsing of `#[cfg_attr(..)]`.
//!
//! Fail-closed: a `cfg_attr` that conditionally grants `#[cfg(..)]`
//! (directly or through a nested `cfg_attr`) gates compilation and must be
//! flagged `cfg-gated` while the item is still analyzed as written. A
//! layout override (`path = ..`) counts only as a top-level applied
//! payload (directly or through a nested `cfg_attr`); a `path` buried
//! inside another payload's arguments or inside a string literal is not
//! layout. Benign helpers (`derive`, lint levels, `doc`, ...) never gate.
//! Unknown conditional attribute payloads are unanalyzable and stay
//! fail-closed (flagged, still analyzed). No cfg engine: conditions are
//! never evaluated.

use architecture_analyzer::rust_analysis::SourceAnalysis;

fn analyze_snippet(code: &str) -> SourceAnalysis {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("aa-rs-cfgattr-{id}-{}", std::process::id()));
    let crate_dir = dir.join("demo");
    std::fs::create_dir_all(crate_dir.join("src")).unwrap();
    std::fs::write(crate_dir.join("src").join("lib.rs"), code).unwrap();
    let analysis =
        architecture_analyzer::rust_analysis::analyze_crate_sources("demo", &crate_dir).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    analysis
}

fn has_reason(analysis: &SourceAnalysis, reason: &str) -> bool {
    analysis.unresolved.iter().any(|item| item.reason == reason)
}

fn uses_path(analysis: &SourceAnalysis, path: &str) -> bool {
    analysis.api_usages.iter().any(|usage| usage.path == path)
}

/// `#[cfg_attr(cond, cfg(..))]` conditionally grants a `cfg` gate: it must
/// be flagged, and the gated code must still be analyzed as written.
#[test]
fn cfg_attr_granting_cfg_is_gated_but_analyzed() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"x\", cfg(feature = \"y\"))]\nfn gated() {\n    foo();\n}\nfn foo() {}\n",
    );
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "cfg_attr granting cfg must flag cfg-gated: {analysis:?}"
    );
    assert!(
        uses_path(&analysis, "foo"),
        "gated body must still be analyzed as written: {analysis:?}"
    );
}

/// A nested `cfg_attr` granting `cfg` is still a gate (structural
/// recursion, not substring matching).
#[test]
fn nested_cfg_attr_granting_cfg_is_gated_but_analyzed() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"a\", cfg_attr(feature = \"b\", cfg(feature = \"c\")))]\nfn gated() {\n    foo();\n}\nfn foo() {}\n",
    );
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "nested cfg_attr granting cfg must flag cfg-gated: {analysis:?}"
    );
    assert!(
        uses_path(&analysis, "foo"),
        "gated body must still be analyzed as written: {analysis:?}"
    );
}

/// A `path = ..` override through a nested `cfg_attr` is both a gate and a
/// non-standard layout.
#[test]
fn nested_cfg_attr_with_path_is_gated_and_layout() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"a\", cfg_attr(feature = \"b\", path = \"other.rs\"))]\nmod routed;\n",
    );
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "nested cfg_attr path change must flag cfg-gated: {analysis:?}"
    );
    assert!(
        has_reason(&analysis, "path-attribute"),
        "nested cfg_attr path change must flag path-attribute: {analysis:?}"
    );
}

/// Direct `#[cfg_attr(cond, path = ..)]` keeps flagging both markers
/// (existing attr-spec behavior, pinned against regression).
#[test]
fn direct_cfg_attr_path_change_is_gated_and_layout() {
    let analysis =
        analyze_snippet("#[cfg_attr(feature = \"x\", path = \"other.rs\")]\nmod routed;\n");
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "direct cfg_attr path change must flag cfg-gated: {analysis:?}"
    );
    assert!(
        has_reason(&analysis, "path-attribute"),
        "direct cfg_attr path change must flag path-attribute: {analysis:?}"
    );
}

/// A derive-only `cfg_attr` merely enables helpers: it must stay
/// non-gating (no blanket gating of `cfg_attr`).
#[test]
fn derive_only_cfg_attr_stays_non_gating() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"x\", derive(Debug))]\nstruct S {\n    plain: u32,\n}\n",
    );
    assert!(
        !has_reason(&analysis, "cfg-gated"),
        "derive-only cfg_attr must not flag cfg-gated: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "derive-only cfg_attr must not flag path-attribute: {analysis:?}"
    );
}

/// A `path =` buried inside another payload's arguments (here a `derive`
/// payload) is not a layout override and does not gate: structural payload
/// parsing, not substring matching.
#[test]
fn path_inside_derive_payload_is_not_layout_nor_gate() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"x\", derive(Foo(path = \"y\")))]\nstruct S {\n    plain: u32,\n}\n",
    );
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "path nested inside a derive payload is not layout: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "cfg-gated"),
        "derive payload stays non-gating even with path-like tokens inside: {analysis:?}"
    );
}

/// A lint-level payload (`allow`) is a benign helper, not a gate.
#[test]
fn allow_only_cfg_attr_stays_non_gating() {
    let analysis = analyze_snippet("#[cfg_attr(feature = \"x\", allow(dead_code))]\nfn f() {}\n");
    assert!(
        !has_reason(&analysis, "cfg-gated"),
        "allow-only cfg_attr must not flag cfg-gated: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "allow-only cfg_attr must not flag path-attribute: {analysis:?}"
    );
}

/// An unknown conditional attribute macro is unanalyzable: fail-closed
/// (flagged) while the item is still analyzed as written.
#[test]
fn unknown_conditional_attr_macro_is_fail_closed_but_analyzed() {
    let analysis = analyze_snippet(
        "#[cfg_attr(feature = \"x\", my_unknown_attr)]\nfn gated() {\n    foo();\n}\nfn foo() {}\n",
    );
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "unknown conditional attr must flag cfg-gated (fail-closed): {analysis:?}"
    );
    assert!(
        uses_path(&analysis, "foo"),
        "gated body must still be analyzed as written: {analysis:?}"
    );
}

/// An unknown conditional attribute macro with arguments is likewise
/// unanalyzable (fail-closed), but its `path`-looking argument is not a
/// layout override: `foo(path = ..)` never moves the module file.
#[test]
fn unknown_attr_with_path_arg_gates_but_is_not_layout() {
    let analysis =
        analyze_snippet("#[cfg_attr(feature = \"x\", foo(path = \"y\"))]\nmod routed;\n");
    assert!(
        has_reason(&analysis, "cfg-gated"),
        "unknown conditional attr with args must flag cfg-gated: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "path nested inside an unknown payload is not layout: {analysis:?}"
    );
}

/// `my_path = ..` is not the layout attribute (existing F3 attr-spec,
/// pinned against regression).
#[test]
fn my_path_assign_is_not_layout_nor_gate() {
    let analysis =
        analyze_snippet("#[cfg_attr(feature = \"x\", my_path = \"other.rs\")]\nmod routed;\n");
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "my_path is not the layout attribute: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "cfg-gated"),
        "non-path name-value payload stays non-gating: {analysis:?}"
    );
}

/// A `path =` inside a string literal is not a layout override.
#[test]
fn path_inside_string_literal_is_not_layout_nor_gate() {
    let analysis =
        analyze_snippet("#[cfg_attr(feature = \"x\", doc = \"path = other.rs\")]\nmod routed;\n");
    assert!(
        !has_reason(&analysis, "path-attribute"),
        "path inside a string literal is not layout: {analysis:?}"
    );
    assert!(
        !has_reason(&analysis, "cfg-gated"),
        "doc-only cfg_attr stays non-gating: {analysis:?}"
    );
}
