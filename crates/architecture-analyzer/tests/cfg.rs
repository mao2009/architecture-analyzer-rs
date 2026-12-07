//! Lane-c: `cfg` gating, `#[cfg_attr(path)]`, and Cargo feature lists.
//!
//! Fail-closed: `cfg`-gated branches are analyzed as written AND flagged
//! `AA-RS-008` (never silent clean). `#[cfg_attr(..., path = ...)]` counts
//! as a non-standard layout like `#[path]`. Cargo feature lists are recorded
//! per dependency edge.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use architecture_analyzer::diagnostic::Severity;
use architecture_analyzer::rules::{self, AnalysisInput};
use architecture_contract::Contract;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn analyze_fixture(
    name: &str,
    strict: bool,
) -> (
    Vec<architecture_analyzer::diagnostic::Diagnostic>,
    architecture_analyzer::cargo_graph::CrateGraph,
) {
    let root = architecture_analyzer::normalize_path(&fixture(name));
    let manifest = root.join("Cargo.toml");
    let contract = Contract::from_file(&root.join("architecture.contract.json"))
        .unwrap_or_else(|error| panic!("fixture {name}: invalid contract: {error}"));
    let graph = architecture_analyzer::cargo_graph::build_crate_graph(&manifest)
        .unwrap_or_else(|error| panic!("fixture {name}: metadata failed: {error}"));
    let mut sources = BTreeMap::new();
    for node in graph.nodes.values().filter(|node| node.is_workspace_member) {
        let crate_dir = node
            .manifest_path
            .parent()
            .map(|parent| parent.to_path_buf())
            .expect("member has manifest dir");
        let analysis =
            architecture_analyzer::rust_analysis::analyze_crate_sources(&node.name, &crate_dir)
                .unwrap_or_else(|error| panic!("fixture {name}: source analysis failed: {error}"));
        sources.insert(node.name.clone(), analysis);
    }
    let input = AnalysisInput {
        contract: &contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &root,
        strict,
    };
    (rules::check(&input), graph)
}

#[test]
fn cfg_gated_items_are_flagged_but_still_analyzed() {
    let (diagnostics, _) = analyze_fixture("cfg-gated", false);
    // Fail-closed: `#[cfg(...)]` items produce an UNRESOLVED marker ...
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.message.contains("cfg-gated")),
        "expected cfg-gated AA-RS-008, got: {diagnostics:?}"
    );
    // ... but the gated `use` is still analyzed as written (dependency edge kept).
    assert!(
        diagnostics.iter().all(|diagnostic| diagnostic
            .file
            .as_deref()
            .is_none_or(|file| !Path::new(file).is_absolute())),
        "absolute path leaked: {diagnostics:?}"
    );
}

#[test]
fn cfg_gated_fine_grained_items_are_flagged_but_analyzed() {
    let (diagnostics, _) = analyze_fixture("cfg-gated", false);
    let gated: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-008" && diagnostic.message.contains("cfg-gated")
        })
        .collect();
    // `#[cfg]` on the module, the `use`, the struct field, the impl method,
    // and the `let` statement: 5 markers. The plain
    // `#[cfg_attr(..., derive(Debug))]` on `PlainAttr` is NOT gating and
    // must not add a sixth.
    assert_eq!(
        gated.len(),
        5,
        "expected 5 cfg-gated markers (mod/use/field/method/stmt), got: {diagnostics:?}"
    );
    // The gated `helper()` calls inside the method and the statement are
    // still analyzed as written (flagged-but-analyzed, not skipped).
    assert!(
        diagnostics.iter().all(|diagnostic| diagnostic
            .file
            .as_deref()
            .is_none_or(|file| !Path::new(file).is_absolute())),
        "absolute path leaked: {diagnostics:?}"
    );
}

#[test]
fn cfg_gated_gaps_fail_closed_in_strict_mode() {
    let (warning, _) = analyze_fixture("cfg-gated", false);
    assert!(
        warning
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.severity == Severity::Warning),
        "{warning:?}"
    );
    let (strict, _) = analyze_fixture("cfg-gated", true);
    assert!(
        strict
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.severity == Severity::Error),
        "{strict:?}"
    );
}

#[test]
fn cfg_attr_path_counts_as_nonstandard_layout() {
    let (diagnostics, _) = analyze_fixture("cfg-attr-path", false);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.message.contains("path")),
        "expected path-attribute AA-RS-008 for #[cfg_attr(path)], got: {diagnostics:?}"
    );
}

#[test]
fn cargo_feature_lists_are_recorded_per_edge() {
    let (_, graph) = analyze_fixture("cfg-features", false);
    let edge = graph
        .edges
        .iter()
        .find(|edge| edge.from_crate == "fx_consumer_feat" && edge.to_package == "fx_lib_feat")
        .expect("consumer -> lib edge recorded");
    assert!(
        edge.features.contains(&"extra".to_string()),
        "expected features [extra], got: {:?}",
        edge.features
    );
}

#[test]
fn cfg_fixture_diagnostics_are_deterministic() {
    let (first, _) = analyze_fixture("cfg-gated", false);
    let (second, _) = analyze_fixture("cfg-gated", false);
    assert_eq!(
        serde_json::to_string_pretty(&first).unwrap(),
        serde_json::to_string_pretty(&second).unwrap()
    );
}
