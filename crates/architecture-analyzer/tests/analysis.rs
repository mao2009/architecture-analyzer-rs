//! End-to-end rule tests over committed fixture workspaces.
//!
//! Each fixture is a synthetic Cargo workspace under
//! `<repo>/tests/fixtures/<name>` with its own `architecture.contract.json`.
//! These tests drive the real `cargo_metadata` + `syn` pipeline (no mocks
//! for the happy/violation paths) and assert rule IDs, severities, and
//! deterministic output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use architecture_analyzer::cargo_graph::{CrateGraph, DependencyEdge, DependencyKind};
use architecture_analyzer::diagnostic::{Diagnostic, Severity};
use architecture_analyzer::rules::{self, AnalysisInput};
use architecture_analyzer::rust_analysis::analyze_crate_sources;
use architecture_contract::Contract;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn analyze_fixture(name: &str, strict: bool) -> Vec<Diagnostic> {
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
        let analysis = analyze_crate_sources(&node.name, &crate_dir)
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
    rules::check(&input)
}

fn rule_ids(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.rule_id.as_str())
        .collect()
}

fn has_error(diagnostics: &[Diagnostic], rule: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.rule_id == rule && diagnostic.severity == Severity::Error)
}

#[test]
fn clean_workspace_has_no_errors() {
    let diagnostics = analyze_fixture("clean", false);
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "expected no errors, got: {diagnostics:?}"
    );
}

#[test]
fn banned_crate_dependency_is_reported() {
    let diagnostics = analyze_fixture("banned-crate-dep", false);
    assert!(has_error(&diagnostics, "AA-RS-001"), "{diagnostics:?}");
    assert!(has_error(&diagnostics, "AA-RS-002"), "{diagnostics:?}");
}

#[test]
fn banned_api_is_reported_direct_and_via_alias() {
    let diagnostics = analyze_fixture("banned-api", false);
    let hits: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-003" && diagnostic.severity == Severity::Error
        })
        .collect();
    // Alias-resolved + direct, both inside the `tool` layer. The identical
    // call in `fx_plain` is out of the scoped ban's layer: no finding.
    assert_eq!(hits.len(), 2, "{diagnostics:?}");
    assert!(
        hits.iter()
            .all(|hit| hit.package.as_deref() == Some("fx_tool")),
        "{diagnostics:?}"
    );
}

#[test]
fn reexport_dependency_is_attributed_to_reexporting_crate() {
    let diagnostics = analyze_fixture("reexport", false);
    assert!(has_error(&diagnostics, "AA-RS-002"), "{diagnostics:?}");
}

#[test]
fn nested_and_inline_modules_are_checked() {
    let diagnostics = analyze_fixture("nested", false);
    let count = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-002" && diagnostic.severity == Severity::Error
        })
        .count();
    assert_eq!(count, 2, "{diagnostics:?}");
}

#[test]
fn unsafe_is_denied() {
    let diagnostics = analyze_fixture("unsafe", false);
    let count = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-006" && diagnostic.severity == Severity::Error
        })
        .count();
    assert_eq!(count, 2, "{diagnostics:?}");
    assert!(rule_ids(&diagnostics).contains(&"AA-RS-006"));
}

#[test]
fn unclassified_crate_is_reported() {
    let diagnostics = analyze_fixture("unclassified", false);
    assert!(has_error(&diagnostics, "AA-RS-004"), "{diagnostics:?}");
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .package
            .as_deref()
            .is_some_and(|package| package.contains("stray"))),
        "{diagnostics:?}"
    );
}

#[test]
fn unresolved_analysis_warns_by_default() {
    let diagnostics = analyze_fixture("unresolved", false);
    let unresolved: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == "AA-RS-008")
        .collect();
    assert!(!unresolved.is_empty(), "{diagnostics:?}");
    assert!(
        unresolved
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Warning),
        "{diagnostics:?}"
    );
}

#[test]
fn diagnostics_are_deterministic() {
    let first = analyze_fixture("banned-crate-dep", false);
    let second = analyze_fixture("banned-crate-dep", false);
    let to_json =
        |diagnostics: &Vec<Diagnostic>| serde_json::to_string_pretty(diagnostics).unwrap();
    assert_eq!(to_json(&first), to_json(&second));
}

#[test]
fn emitted_files_are_workspace_relative() {
    // Reproducibility: no absolute checkout paths in diagnostics.
    for name in [
        "clean",
        "banned-crate-dep",
        "banned-api",
        "reexport",
        "nested",
        "unsafe",
        "unclassified",
        "unresolved",
        "kinds",
    ] {
        for diagnostic in analyze_fixture(name, false) {
            if let Some(file) = diagnostic.file {
                assert!(
                    !std::path::Path::new(&file).is_absolute(),
                    "{name}: absolute path leaked: {file}"
                );
            }
        }
    }
}

#[test]
fn dependency_kinds_are_distinguished() {
    let diagnostics = analyze_fixture("kinds", false);
    // Renamed normal + target-specific deps are errors; dev/build are warnings.
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-001" && diagnostic.severity == Severity::Error
        })
        .collect();
    let warnings: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-001" && diagnostic.severity == Severity::Warning
        })
        .collect();
    assert_eq!(errors.len(), 2, "{diagnostics:?}");
    assert_eq!(warnings.len(), 2, "{diagnostics:?}");

    // Rename + target-specific edges are recorded faithfully in the graph.
    let manifest = fixture("kinds").join("Cargo.toml");
    let graph = architecture_analyzer::cargo_graph::build_crate_graph(&manifest).unwrap();
    let renamed = graph
        .edges
        .iter()
        .find(|edge| edge.to_extern_name == "fx_renamed")
        .expect("renamed edge recorded");
    assert_eq!(renamed.to_package, "fx_lib");
    assert!(graph.edges.iter().any(|edge| edge.target_specific));
    assert!(graph
        .edges
        .iter()
        .any(|edge| edge.kind == DependencyKind::Dev));
    assert!(graph
        .edges
        .iter()
        .any(|edge| edge.kind == DependencyKind::Build));
}

#[test]
fn external_crate_lists_are_enforced() {
    use architecture_analyzer::cargo_graph::CrateNode;

    let mut contract = Contract::from_json_str(
        r#"{
            "schema_version": 1,
            "layers": [{"name": "app", "crates": ["fx_consumer"]}],
            "rules": {
                "allow": [],
                "denied_external_crates": ["openssl"],
                "allowed_external_crates": ["serde"],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "allow"}
        }"#,
    )
    .unwrap();

    let mut graph = CrateGraph::default();
    graph.nodes.insert(
        "fx_consumer".to_string(),
        CrateNode {
            name: "fx_consumer".to_string(),
            package_name: "fx_consumer".to_string(),
            manifest_path: PathBuf::from("fx_consumer/Cargo.toml"),
            is_workspace_member: true,
            is_external: false,
        },
    );
    let edge = |package: &str| DependencyEdge {
        from_crate: "fx_consumer".to_string(),
        to_extern_name: package.replace('-', "_"),
        to_package: package.to_string(),
        kind: DependencyKind::Normal,
        optional: false,
        target_specific: false,
        features: Vec::new(),
    };
    graph.edges.push(edge("openssl"));
    graph.edges.push(edge("mystery_crate"));

    let sources = BTreeMap::new();
    let root = PathBuf::from(".");
    let input = AnalysisInput {
        contract: &contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &root,
        strict: false,
    };
    let diagnostics = rules::check(&input);
    // `openssl` is denied; `mystery_crate` is not in the allow-list.
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.rule_id == "AA-RS-005")
            .count(),
        2,
        "{diagnostics:?}"
    );

    // Allowing the unknown crate clears one finding.
    contract.rules.allowed_external_crates = None;
    contract.rules.denied_external_crates = vec!["openssl".to_string()];
    let input = AnalysisInput {
        contract: &contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &root,
        strict: false,
    };
    let diagnostics = rules::check(&input);
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.rule_id == "AA-RS-005")
            .count(),
        1,
        "{diagnostics:?}"
    );
}
