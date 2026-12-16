//! Drift (contract hygiene) tests: dead-policy and contradiction detection.
//!
//! Lane A (R2, issue #2) owns this file plus `src/drift.rs`,
//! `tests/fixtures/drift-*/`, `docs/drift.md`, and appended cases in
//! `architecture-contract/tests/schema.rs`.
//!
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use architecture_analyzer::cargo_graph::{CrateGraph, CrateNode, DependencyEdge, DependencyKind};
use architecture_analyzer::diagnostic::{Precision, Severity};
use architecture_analyzer::rust_analysis::{
    analyze_crate_sources, ModuleDepKind, ModuleDependency, SourceAnalysis,
};
use architecture_contract::Contract;

use architecture_analyzer::drift::{
    check_drift, DriftDiagnostic, DriftInput, RULE_CONTRADICTION, RULE_DEAD_POLICY,
};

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
        features: Vec::new(),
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

fn check(contract: &Contract, graph: &CrateGraph, strict: bool) -> Vec<DriftDiagnostic> {
    check_with_sources(contract, graph, &BTreeMap::new(), strict)
}

fn check_with_sources(
    contract: &Contract,
    graph: &CrateGraph,
    sources: &BTreeMap<String, SourceAnalysis>,
    strict: bool,
) -> Vec<DriftDiagnostic> {
    let input = DriftInput {
        contract,
        graph,
        sources,
        strict,
    };
    check_drift(&input)
}

fn module_dep(from: &str, to: &str, kind: ModuleDepKind) -> ModuleDependency {
    ModuleDependency {
        from_module: from.to_string(),
        to_module: to.to_string(),
        file: PathBuf::from("src/lib.rs"),
        line: 1,
        kind,
        precision: Precision::Confirmed,
    }
}

/// Contract with a modules-only layer (`mcp-test`) that can never be the
/// source of a crate-graph edge: only module-level `use` edges can exercise
/// its allow.
fn module_contract() -> Contract {
    contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"]},
                {"name": "mcp-test", "modules": ["fx_app::tests", "fx_app::tests::*"]}
            ],
            "rules": {
                "allow": [{"from": "mcp-test", "to": "core"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    )
}

fn sources_with(deps: Vec<ModuleDependency>) -> BTreeMap<String, SourceAnalysis> {
    let mut sources = BTreeMap::new();
    sources.insert(
        "fx_app".to_string(),
        SourceAnalysis {
            module_dependencies: deps,
            ..SourceAnalysis::default()
        },
    );
    sources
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

#[test]
fn module_use_edge_exercises_allow() {
    // A modules-only layer cannot appear as the source of a crate-graph edge;
    // its allow is exercised only by a module-level `use` edge.
    let contract = module_contract();
    let graph = graph_with(vec![]);
    let sources = sources_with(vec![module_dep(
        "fx_app::tests",
        "fx_core::helper",
        ModuleDepKind::Use,
    )]);
    let findings = check_with_sources(&contract, &graph, &sources, false);
    assert!(
        !findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY),
        "{findings:?}"
    );
}

#[test]
fn module_only_allow_without_module_edge_is_dead() {
    // Same contract, no module edge: the allow still rots, and strict mode
    // still escalates it to an error.
    let contract = module_contract();
    let graph = graph_with(vec![]);
    let sources = BTreeMap::new();
    let warning = check_with_sources(&contract, &graph, &sources, false);
    let hits: Vec<_> = warning
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{warning:?}");
    assert_eq!(hits[0].severity, Severity::Warning, "{warning:?}");

    let strict = check_with_sources(&contract, &graph, &sources, true);
    let hits: Vec<_> = strict
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{strict:?}");
    assert_eq!(hits[0].severity, Severity::Error, "{strict:?}");
}

#[test]
fn mod_declaration_does_not_exercise_allow() {
    // `mod` declarations express containment, not a layer reference, the same
    // exclusion AA-RS-002 applies. The nested module classifies to `core`, so
    // without the exclusion the observed pair would be (mcp-test, core) and
    // the allow would look alive.
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"], "modules": ["fx_app::tests::nested"]},
                {"name": "mcp-test", "modules": ["fx_app::tests"]}
            ],
            "rules": {
                "allow": [{"from": "mcp-test", "to": "core"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    let sources = sources_with(vec![module_dep(
        "fx_app::tests",
        "fx_app::tests::nested",
        ModuleDepKind::ModDeclaration,
    )]);
    let findings = check_with_sources(&contract, &graph, &sources, false);
    let hits: Vec<_> = findings
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{findings:?}");
    assert_eq!(
        hits[0].contract_ref.as_deref(),
        Some("rules/allow: mcp-test -> core"),
        "{findings:?}"
    );
}

#[test]
fn use_from_module_outside_layer_does_not_exercise_allow() {
    // `fx_app::prod` classifies as `app`, not `mcp-test`. The app -> core
    // allow is exercised by that production use while mcp-test -> core stays
    // dead, so source-side module classification is observable both ways.
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_app"]},
                {"name": "core", "crates": ["fx_core"]},
                {"name": "mcp-test", "modules": ["fx_app::tests", "fx_app::tests::*"]}
            ],
            "rules": {
                "allow": [
                    {"from": "app", "to": "core"},
                    {"from": "mcp-test", "to": "core"}
                ],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let graph = graph_with(vec![]);
    let sources = sources_with(vec![module_dep(
        "fx_app::prod",
        "fx_core::helper",
        ModuleDepKind::Use,
    )]);
    let findings = check_with_sources(&contract, &graph, &sources, false);
    let hits: Vec<_> = findings
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY)
        .collect();
    assert_eq!(hits.len(), 1, "{findings:?}");
    assert_eq!(
        hits[0].contract_ref.as_deref(),
        Some("rules/allow: mcp-test -> core"),
        "{findings:?}"
    );
}

#[test]
fn cfg_test_gated_use_counts_as_observed() {
    // Policy pin: source analysis records `#[cfg(test)]`-gated `use` edges as
    // written (the gate stays an AA-RS-008 `cfg-gated` unresolved marker, it
    // does not drop the edge), so drift treats them as observed. This matches
    // AA-RS-002, which also checks gated module dependencies.
    let crate_dir = fixture("strict-cfg-testmod/crates/fx_testmod");
    let analysis = analyze_crate_sources("fx_testmod", &crate_dir)
        .expect("strict-cfg-testmod fixture must analyze");
    assert!(
        analysis
            .unresolved
            .iter()
            .any(|unresolved| unresolved.reason == "cfg-gated"),
        "the cfg gate must remain an AA-RS-008 marker: {:?}",
        analysis.unresolved
    );

    let mut sources = BTreeMap::new();
    sources.insert("fx_testmod".to_string(), analysis);
    let contract = contract(
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "app", "crates": ["fx_testmod"]},
                {"name": "testscope", "modules": ["fx_testmod::tests", "fx_testmod::tests::*"]}
            ],
            "rules": {
                "allow": [{"from": "testscope", "to": "app"}],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#,
    );
    let mut graph = CrateGraph::default();
    graph
        .nodes
        .insert("fx_testmod".to_string(), node("fx_testmod"));
    let findings = check_with_sources(&contract, &graph, &sources, false);
    assert!(
        !findings
            .iter()
            .any(|diagnostic| diagnostic.rule_id == RULE_DEAD_POLICY),
        "{findings:?}"
    );
}
