//! Drift (contract hygiene) tests: dead-policy and contradiction detection.
//!
//! Lane A (R2, issue #2) owns this file plus `src/drift.rs`,
//! `tests/fixtures/drift-*/`, `docs/drift.md`, and appended cases in
//! `architecture-contract/tests/schema.rs`.
//!
//! The drift module is loaded by path (`#[path]`) instead of via `lib.rs`
//! so parallel R2 lanes can each add a module without conflicting on the
//! crate root. The supervisor wires the modules together at merge time.

#[path = "../src/drift.rs"]
mod drift;

use std::path::{Path, PathBuf};

use architecture_analyzer::cargo_graph::{CrateGraph, CrateNode, DependencyEdge, DependencyKind};
use architecture_analyzer::diagnostic::Severity;
use architecture_contract::Contract;

use drift::{DriftInput, RULE_CONTRADICTION, RULE_DEAD_POLICY};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn load_fixture_contract(name: &str) -> Contract {
    let path = fixture(name).join("architecture.contract.json");
    Contract::from_file(&path)
        .unwrap_or_else(|error| panic!("fixture {name}: invalid contract: {error}"))
}

fn node(name: &str) -> CrateNode {
    CrateNode {
        name: name.to_string(),
        package_name: name.to_string(),
        manifest_path: PathBuf::from(format!("crates/{name}/Cargo.toml")),
        is_workspace_member: true,
        is_external: false,
    }
}

fn edge(from: &str, to: &str) -> DependencyEdge {
    DependencyEdge {
        from_crate: from.to_string(),
        to_extern_name: to.to_string(),
        to_package: to.to_string(),
        kind: DependencyKind::Normal,
        optional: false,
        target_specific: false,
    }
}

fn contract(text: &str) -> Contract {
    Contract::from_json_str(text).expect("inline contract must validate")
}

fn sample_contract() -> Contract {
    contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"]}
            ],
            "rules": {
                "allow": [{"from": "app", "to": "core"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    )
}

fn graph_with(edges: Vec<DependencyEdge>) -> CrateGraph {
    let mut graph = CrateGraph::default();
    graph.nodes.insert("fx_app".to_string(), node("fx_app"));
    graph.nodes.insert("fx_core".to_string(), node("fx_core"));
    graph.edges = edges;
    graph
}

fn check(contract: &Contract, graph: &CrateGraph, strict: bool) -> Vec<drift::DriftDiagnostic> {
    let input = DriftInput {
        contract,
        graph,
        strict,
    };
    drift::check_drift(&input)
}

fn has(contract: &Contract, graph: &CrateGraph, strict: bool, rule: &str) -> bool {
    check(contract, graph, strict)
        .iter()
        .any(|diagnostic| diagnostic.rule_id == rule)
}

#[test]
fn allow_deny_overlap_is_a_contradiction_error() {
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"]}
            ],
            "rules": {
                "allow": [{"from": "app", "to": "core"}],
                "deny": [{"from": "app", "to": "core", "reason": "Accidental overlap."}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    let hits: Vec<_> = findings
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION)
        .collect();
    assert_eq!(hits.len(), 1, "{findings:?}");
    assert_eq!(hits[0].severity, Severity::Error, "{findings:?}");
}

#[test]
fn self_deny_contradicts_implicit_same_layer_allow() {
    // Same-layer references are always allowed, so an explicit self-deny
    // can never be satisfied: a contradiction, not a rule.
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [{"name": "app", "crates": ["fx_app"]}],
            "rules": {
                "allow": [],
                "deny": [{"from": "app", "to": "app"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    assert!(has(&contract, &graph, false, RULE_CONTRADICTION));
}

#[test]
fn external_allow_deny_overlap_is_a_contradiction() {
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [{"name": "app", "crates": ["fx_app"]}],
            "rules": {
                "allow": [],
                "denied_external_crates": ["openssl"],
                "allowed_external_crates": ["openssl", "serde"],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    let findings = check(&contract, &graph, false);
    assert!(
        findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION
                && diagnostic.severity == Severity::Error),
        "{findings:?}"
    );
}

#[test]
fn redundant_self_allow_is_dead_policy() {
    // Same-layer references need no explicit allow: the rule is redundant.
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [{"name": "app", "crates": ["fx_app"]}],
            "rules": {
                "allow": [{"from": "app", "to": "app"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    let findings = check(&contract, &graph, false);
    assert!(
        findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY
                && diagnostic.severity == Severity::Warning),
        "{findings:?}"
    );
}

#[test]
fn unused_allow_rule_warns_but_does_not_error() {
    let contract = sample_contract();
    let graph = graph_with(vec![]);
    let findings = check(&contract, &graph, false);
    let hits: Vec<_> = findings
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{findings:?}");
    assert_eq!(hits[0].severity, Severity::Warning, "{findings:?}");
    assert!(
        !findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION),
        "{findings:?}"
    );
}

#[test]
fn unused_allow_rule_escalates_under_strict() {
    let contract = sample_contract();
    let graph = graph_with(vec![]);
    let findings = check(&contract, &graph, true);
    let hits: Vec<_> = findings
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{findings:?}");
    assert_eq!(hits[0].severity, Severity::Error, "{findings:?}");
}

#[test]
fn exercised_allow_rule_is_not_dead() {
    let contract = sample_contract();
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    assert!(
        !findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY),
        "{findings:?}"
    );
    assert!(
        !findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION),
        "{findings:?}"
    );
}

#[test]
fn unknown_layer_reference_is_fail_closed() {
    // Contracts built programmatically can bypass `Contract::validate`;
    // drift analysis must flag dangling references, never silently pass.
    let mut contract = sample_contract();
    contract
        .rules
        .allow
        .push(architecture_contract::DependencyRule {
            from: "app".to_string(),
            to: "void".to_string(),
            reason: None,
        });
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    assert!(
        findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION
                && diagnostic.severity == Severity::Error),
        "{findings:?}"
    );
}

#[test]
fn drift_findings_are_deterministic() {
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"]},
                {"name": "util", "crates": ["fx_util"]}
            ],
            "rules": {
                "allow": [
                    {"from": "app", "to": "core"},
                    {"from": "app", "to": "util"},
                    {"from": "app", "to": "core"}
                ],
                "deny": [{"from": "app", "to": "core"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    let first = serde_json::to_string_pretty(&check(&contract, &graph, false)).unwrap();
    let second = serde_json::to_string_pretty(&check(&contract, &graph, false)).unwrap();
    assert_eq!(first, second);
    assert!(first.contains(RULE_CONTRADICTION));
    assert!(first.contains(RULE_DEAD_POLICY));
}

#[test]
fn drift_fixture_contracts_load() {
    // Fixture contracts must stay valid under both the JSON Schema and the
    // contract model: drift findings are analysis-level, never parse-level.
    for name in ["drift-clean", "drift-dead-allow", "drift-contradiction"] {
        let path = fixture(name).join("architecture.contract.json");
        let text = std::fs::read_to_string(&path).expect("fixture contract readable");
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(parsed["schema_version"], 1, "{name}");
        load_fixture_contract(name);
    }
}

#[test]
fn drift_clean_fixture_has_no_drift_findings() {
    let contract = load_fixture_contract("drift-clean");
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn drift_dead_allow_fixture_warns() {
    let contract = load_fixture_contract("drift-dead-allow");
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    assert!(
        findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY
                && diagnostic.severity == Severity::Warning),
        "{findings:?}"
    );
}

#[test]
fn drift_contradiction_fixture_errors() {
    let contract = load_fixture_contract("drift-contradiction");
    let graph = graph_with(vec![edge("fx_app", "fx_core")]);
    let findings = check(&contract, &graph, false);
    assert!(
        findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_CONTRADICTION
                && diagnostic.severity == Severity::Error),
        "{findings:?}"
    );
}
