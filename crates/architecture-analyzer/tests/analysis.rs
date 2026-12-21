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
use architecture_analyzer::diagnostic::{Diagnostic, Precision, Severity};
use architecture_analyzer::rules::{self, AnalysisInput};
use architecture_analyzer::rust_analysis::analyze_crate_sources;
use architecture_contract::Contract;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn analyze_fixture(name: &str, strict: bool) -> Vec<Diagnostic> {
    analyze_fixture_with_contract(name, "architecture.contract.json", strict)
}

fn analyze_fixture_with_contract(name: &str, contract_file: &str, strict: bool) -> Vec<Diagnostic> {
    let root = architecture_analyzer::normalize_path(&fixture(name));
    let manifest = root.join("Cargo.toml");
    let contract = Contract::from_file(&root.join(contract_file))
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
fn process_boundary_allows_backend_and_flags_violations() {
    let diagnostics = analyze_fixture("process-boundary", false);
    let with_rule = |rule: &str| -> Vec<&Diagnostic> {
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.rule_id == rule)
            .collect()
    };
    let boundary = with_rule("AA-RS-014");
    // fx_app: direct + alias (both static) plus the dynamic site (still a
    // boundary violation); fx_ambiguous: ambiguous constructor; fx_loose:
    // unclassified site. fx_platform: four allowed spawn spellings, none
    // flagged.
    assert_eq!(boundary.len(), 5, "{diagnostics:?}");
    assert!(
        boundary
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Error),
        "deny mode is an error: {boundary:?}"
    );
    assert!(
        boundary
            .iter()
            .any(|diagnostic| diagnostic.package.as_deref() == Some("fx_loose")),
        "an unclassified spawn site fails closed: {boundary:?}"
    );
    assert!(
        boundary
            .iter()
            .all(|diagnostic| diagnostic.package.as_deref() != Some("fx_platform")),
        "the allowed backend layer must stay clean: {boundary:?}"
    );
    let unresolved = with_rule("AA-RS-015");
    assert_eq!(unresolved.len(), 2, "{diagnostics:?}");
    let app_unresolved = unresolved
        .iter()
        .find(|diagnostic| diagnostic.package.as_deref() == Some("fx_app"))
        .expect("dynamic app spawn");
    assert_eq!(app_unresolved.precision, Some(Precision::Unresolved));
    assert!(
        app_unresolved.message.contains("dynamic program argument"),
        "dynamic program must be reported, never guessed: {}",
        app_unresolved.message
    );
    // Ambiguity is an unresolved outcome, not a discard: the site keeps its
    // written path and raw program argument.
    let ambiguous = unresolved
        .iter()
        .find(|diagnostic| diagnostic.package.as_deref() == Some("fx_ambiguous"))
        .unwrap_or_else(|| panic!("ambiguous spawn must be reported: {diagnostics:?}"));
    assert_eq!(ambiguous.precision, Some(Precision::Unresolved));
    assert_eq!(
        ambiguous.reason.as_deref(),
        Some("ambiguous-process-command")
    );
    assert!(
        ambiguous.message.contains("Command::new"),
        "{}",
        ambiguous.message
    );
}

#[test]
fn process_policy_disabled_leaves_behavior_unchanged() {
    let diagnostics = analyze_fixture_with_contract(
        "process-boundary",
        "architecture.contract.no-process.json",
        false,
    );
    assert!(
        diagnostics.iter().all(
            |diagnostic| diagnostic.rule_id != "AA-RS-014" && diagnostic.rule_id != "AA-RS-015"
        ),
        "an absent process_policy disables process analysis: {diagnostics:?}"
    );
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
        "cycles-basic",
        "exceptions-basic",
        "baseline-basic",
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

// Lane D (R2) tests: module cycles (AA-RS-011), per-occurrence exceptions
// with required justification, and baseline ratcheting.

#[test]
fn module_cycle_is_reported() {
    // `fx_cycle::a` <-> `fx_cycle::b` form a two-module dependency cycle.
    // Same-layer edges are allowed, so the only error must be the cycle.
    let diagnostics = analyze_fixture("cycles-basic", false);
    let cycles: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.rule_id == "AA-RS-011" && diagnostic.severity == Severity::Error
        })
        .collect();
    assert_eq!(cycles.len(), 1, "{diagnostics:?}");
    assert!(
        cycles[0].message.contains("fx_cycle::a") && cycles[0].message.contains("fx_cycle::b"),
        "{diagnostics:?}"
    );
}

#[test]
fn exception_exact_match_suppresses_only_the_matching_finding() {
    // The fixture contract carries one exception for the AA-RS-002 finding;
    // the AA-RS-001 crate-edge finding for the same dependency must survive.
    let diagnostics = analyze_fixture("exceptions-basic", false);
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-002"
                && diagnostic.severity == Severity::Error),
        "exact-match exception must suppress AA-RS-002: {diagnostics:?}"
    );
    assert!(
        has_error(&diagnostics, "AA-RS-001"),
        "AA-RS-001 must survive an AA-RS-002-only exception: {diagnostics:?}"
    );
}

#[test]
fn exception_requires_a_justification() {
    let bad = r#"{
        "schema_version": 1,
        "layers": [
            { "name": "db", "crates": ["fx_db"] },
            { "name": "ui", "crates": ["fx_ui"] }
        ],
        "rules": { "allow": [] },
        "unclassified": { "mode": "deny" },
        "exceptions": [{ "rule_id": "AA-RS-001", "reason": "   " }]
    }"#;
    assert!(
        Contract::from_json_str(bad).is_err(),
        "exceptions without a justification must be rejected"
    );
}

#[test]
fn exception_never_hides_unresolved_findings() {
    use architecture_analyzer::diagnostic::Precision;
    use architecture_contract::Exception;

    let diagnostics = vec![Diagnostic {
        rule_id: "AA-RS-008".to_string(),
        severity: Severity::Warning,
        message: "analysis of 'x' is incomplete (macro-expansion); absence of findings here is not proof of conformance".to_string(),
        package: Some("fx_glob".to_string()),
        module: None,
        file: Some("crates/fx_glob/src/lib.rs".to_string()),
        line: Some(1),
        column: None,
        contract_ref: None,
        evidence: None,
        precision: Some(Precision::Unresolved),
        hint: None,
        reason: None,
        layer: None,
        obscured_module: None,
    }];
    let exceptions = vec![Exception {
        rule_id: "AA-RS-008".to_string(),
        package: Some("fx_glob".to_string()),
        module: None,
        file: None,
        line: None,
        reason: "trying to hide a gap (must never work)".to_string(),
    }];
    let kept = rules::apply_exceptions(&diagnostics, &exceptions);
    assert_eq!(
        kept.len(),
        1,
        "AA-RS-008 must never be suppressed: {kept:?}"
    );
}

#[test]
fn baseline_compare_ratchets_legacy_findings() {
    use architecture_contract::Baseline;

    let diagnostics = analyze_fixture("baseline-basic", false);
    assert!(has_error(&diagnostics, "AA-RS-001"), "{diagnostics:?}");
    let path = fixture("baseline-basic").join("architecture.baseline.json");
    let baseline = Baseline::from_file(&path)
        .unwrap_or_else(|error| panic!("baseline-basic: invalid baseline: {error}"));
    // Every current finding is captured in the baseline: nothing new.
    assert!(
        rules::baseline_new_findings(&diagnostics, &baseline).is_empty(),
        "{diagnostics:?}"
    );
    // An empty baseline surfaces every finding as new.
    let empty = Baseline {
        version: architecture_contract::BASELINE_VERSION,
        entries: Vec::new(),
    };
    assert_eq!(
        rules::baseline_new_findings(&diagnostics, &empty).len(),
        diagnostics.len(),
        "{diagnostics:?}"
    );
    // A stale entry (no matching finding) is reported for cleanup.
    let mut stale_baseline = baseline.clone();
    stale_baseline
        .entries
        .push(architecture_contract::BaselineEntry {
            rule_id: "AA-RS-003".to_string(),
            package: None,
            module: None,
            file: None,
            line: None,
            message: None,
        });
    assert_eq!(
        rules::baseline_stale_entries(&diagnostics, &stale_baseline).len(),
        1,
        "{diagnostics:?}"
    );
}

#[test]
fn baseline_never_matches_unresolved_findings() {
    // F-01: mirror the AA-RS-008 exception guard so baseline entries NEVER
    // match unresolved diagnostics, on either side.
    use architecture_analyzer::diagnostic::Precision;
    use architecture_contract::{Baseline, BaselineEntry};

    let diagnostic = Diagnostic {
        rule_id: "AA-RS-008".to_string(),
        severity: Severity::Warning,
        message: "analysis of 'x' is incomplete (test)".to_string(),
        package: Some("fx_a".to_string()),
        module: None,
        file: Some("crates/fx_a/src/lib.rs".to_string()),
        line: Some(1),
        column: None,
        contract_ref: None,
        evidence: None,
        precision: Some(Precision::Unresolved),
        hint: None,
        reason: None,
        layer: None,
        obscured_module: None,
    };
    let baseline = Baseline {
        version: architecture_contract::BASELINE_VERSION,
        entries: vec![BaselineEntry {
            rule_id: "AA-RS-008".to_string(),
            package: Some("fx_a".to_string()),
            module: None,
            file: Some("crates/fx_a/src/lib.rs".to_string()),
            line: Some(1),
            message: None,
        }],
    };
    // Even an exactly matching entry must not suppress the gap: it is new.
    assert_eq!(
        rules::baseline_new_findings(std::slice::from_ref(&diagnostic), &baseline).len(),
        1,
        "matching AA-RS-008 baseline must still surface as new"
    );
    // Symmetrically, the entry is stale because it matches nothing.
    assert_eq!(
        rules::baseline_stale_entries(&[diagnostic], &baseline).len(),
        1,
        "AA-RS-008 baseline entry must never match"
    );
}

#[test]
fn unused_exceptions_return_non_matching_entries() {
    // F-03: dead exceptions must be observable.
    use architecture_contract::Exception;

    let diagnostics = vec![Diagnostic::new("AA-RS-001", Severity::Error, "dep")];
    let matching = Exception {
        rule_id: "AA-RS-001".to_string(),
        package: None,
        module: None,
        file: None,
        line: None,
        reason: "matches everything of this rule".to_string(),
    };
    let dead = Exception {
        rule_id: "AA-RS-003".to_string(),
        package: None,
        module: None,
        file: None,
        line: None,
        reason: "matches nothing".to_string(),
    };
    let unused = rules::unused_exceptions(&diagnostics, &[matching.clone(), dead.clone()]);
    assert_eq!(unused, vec![dead], "only the non-matching entry is unused");
}

#[test]
fn check_reports_unused_exceptions_as_drift_warning_or_strict_error() {
    // F-03: wire unused exceptions into check() as AA-RS-012, mirroring
    // drift-010 semantics (Warning default, Error under strict).
    use architecture_analyzer::cargo_graph::{CrateGraph, CrateNode};

    let contract = Contract::from_json_str(
        r#"{
            "schema_version": 1,
            "layers": [{"name": "app", "crates": ["fx_app"]}],
            "rules": {"unsafe_policy": {"mode": "warn"}},
            "unclassified": {"mode": "allow"},
            "exceptions": [{"rule_id": "AA-RS-001", "reason": "stale, matches nothing"}]
        }"#,
    )
    .unwrap();
    let mut graph = CrateGraph::default();
    graph.nodes.insert(
        "fx_app".to_string(),
        CrateNode {
            name: "fx_app".to_string(),
            package_name: "fx_app".to_string(),
            manifest_path: PathBuf::from("fx_app/Cargo.toml"),
            is_workspace_member: true,
            is_external: false,
        },
    );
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
    let unused: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == "AA-RS-012")
        .collect();
    assert_eq!(
        unused.len(),
        1,
        "dead exception must be reported: {diagnostics:?}"
    );
    assert_eq!(unused[0].severity, Severity::Warning, "{diagnostics:?}");

    let input = AnalysisInput {
        contract: &contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &root,
        strict: true,
    };
    let diagnostics = rules::check(&input);
    let unused: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == "AA-RS-012")
        .collect();
    assert_eq!(unused.len(), 1, "{diagnostics:?}");
    assert_eq!(unused[0].severity, Severity::Error, "{diagnostics:?}");
}

#[test]
fn baseline_scoped_entries_distinguish_file_and_line() {
    // F-04: guard against wildcard over-suppression. A scoped entry must not
    // hide a finding that moved to a different file/line.
    use architecture_contract::{Baseline, BaselineEntry};

    let diagnostic = Diagnostic {
        rule_id: "AA-RS-002".to_string(),
        severity: Severity::Error,
        message: "module 'fx_ui' must not depend on 'fx_db'".to_string(),
        package: Some("fx_ui".to_string()),
        module: Some("fx_ui".to_string()),
        file: Some("crates/fx_ui/src/lib.rs".to_string()),
        line: Some(7),
        column: None,
        contract_ref: None,
        evidence: None,
        precision: None,
        hint: None,
        reason: None,
        layer: None,
        obscured_module: None,
    };
    let baseline = Baseline {
        version: architecture_contract::BASELINE_VERSION,
        entries: vec![BaselineEntry {
            rule_id: diagnostic.rule_id.clone(),
            package: diagnostic.package.clone(),
            module: diagnostic.module.clone(),
            file: diagnostic.file.clone(),
            line: diagnostic.line,
            message: None,
        }],
    };
    assert!(
        rules::baseline_new_findings(std::slice::from_ref(&diagnostic), &baseline).is_empty(),
        "exact scoped entry must match"
    );
    let mut moved_file = diagnostic.clone();
    moved_file.file = Some("crates/fx_ui/src/moved.rs".to_string());
    assert_eq!(
        rules::baseline_new_findings(&[moved_file], &baseline).len(),
        1,
        "changed file must surface as new"
    );
    let mut moved_line = diagnostic.clone();
    moved_line.line = Some(8);
    assert_eq!(
        rules::baseline_new_findings(&[moved_line], &baseline).len(),
        1,
        "changed line must surface as new"
    );
}
