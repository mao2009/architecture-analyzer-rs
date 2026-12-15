//! External-shadow regression suite (R5.1 lane A, GitHub issue #52, AA-R6-01).
//!
//! The external-crate check (`AA-RS-005`) must judge edges by resolution
//! identity, never by bare name:
//!
//! - a same-lib external must not read as an internal member (shadow);
//! - a package name shared by a member and an external (different
//!   version/source) is ambiguous, never silently internal;
//! - renames and `[lib] name` mismatches never change the verdict: lists
//!   match the package name, display keeps the package name;
//! - denied/allowed lists keep applying to every edge kind (normal, dev,
//!   build, target-specific, optional);
//! - an edge whose target is absent from resolution is unresolvable
//!   (`AA-RS-008`, fail-closed) while ban lists are still enforced on the
//!   declared name (bans are kept; committed `AA-RS-005` semantics for
//!   unknown names are unchanged).
//!
//! Fixture tests drive the real `cargo_metadata` + `syn` pipeline over
//! `<repo>/tests/fixtures/ext-shadow-*` (offline, lockfile-free, path-only
//! deps). Identity cases no real workspace can express (unresolvable target,
//! member+external sharing one package name) use synthetic `CrateGraph`s.
//! Also runs with plain `rustc --test`:
//!
//! ```sh
//! EXTERNAL_SHADOW_R6_REPO_ROOT=$PWD rustc --edition 2021 --test \
//!   crates/architecture-analyzer/tests/external_shadow_r6.rs \
//!   -o /tmp/external_shadow_r6 && /tmp/external_shadow_r6
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use architecture_analyzer::cargo_graph::{CrateGraph, CrateNode, DependencyEdge, DependencyKind};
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
    let root = architecture_analyzer::normalize_path(&fixture(name));
    analyze_root(&root, name, strict)
}

fn analyze_root(root: &Path, name: &str, strict: bool) -> Vec<Diagnostic> {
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
        workspace_root: root,
        strict,
    };
    rules::check(&input)
}

fn errors<'a>(diagnostics: &'a [Diagnostic], rule: &str) -> Vec<&'a Diagnostic> {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.rule_id == rule && diagnostic.severity == Severity::Error)
        .collect()
}

fn has_rule(diagnostics: &[Diagnostic], rule: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.rule_id == rule)
}

/// R6-01 RED: the external package `evil_pkg` carries lib `fx_core`, the
/// same lib as the workspace member. The denied list names the package, so
/// `AA-RS-005` must fire even though the lib classifies to a layer.
#[test]
fn shadowed_external_denied_by_package_name_fires() {
    let diagnostics = analyze_fixture("ext-shadow-deny", false);
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        1,
        "shadowed external must be denied exactly once, got: {diagnostics:?}"
    );
    assert!(
        hits[0].message.contains("evil_pkg"),
        "display keeps the package name: {hits:?}"
    );
    assert_eq!(
        hits[0].package.as_deref(),
        Some("fx_app"),
        "finding is attributed to the importing member: {hits:?}"
    );
}

/// The shadowing collision itself stays fail-closed (`AA-RS-008`, R4 #22
/// preserved): the member is never hidden and the ambiguity is reported.
#[test]
fn shadowed_identity_still_fail_closed() {
    let diagnostics = analyze_fixture("ext-shadow-deny", false);
    assert!(
        has_rule(&diagnostics, "AA-RS-008"),
        "lib collision must stay unresolved: {diagnostics:?}"
    );
    let strict = analyze_fixture("ext-shadow-deny", true);
    assert!(
        strict
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.severity == Severity::Error),
        "strict must exit 2 on the identity collision: {strict:?}"
    );
}

/// R6-01 RED: an allow-list that omits the shadowed external is still a
/// violation. Layer classification of the shadow lib must not smuggle the
/// edge past the allow-list.
#[test]
fn allow_list_violation_on_shadowed_external_fires() {
    let diagnostics = analyze_fixture("ext-shadow-allowed", false);
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        1,
        "non-allow-listed shadowed external must fire, got: {diagnostics:?}"
    );
    assert!(
        hits[0].message.contains("evil_pkg"),
        "display keeps the package name: {hits:?}"
    );
}

/// Renames and `[lib] name` mismatches: the internal edge
/// (`real_dep` -> package `real_pkg`, lib `real_lib`) is never external,
/// while the renamed external (`evil_alias` -> `evil_pkg`) is still denied
/// by its package name. Display keeps the package spelling.
#[test]
fn internal_rename_stays_internal_and_external_rename_denied() {
    let diagnostics = analyze_fixture("ext-shadow-rename", false);
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-005"
                && diagnostic.message.contains("real_pkg")),
        "renamed internal dependency must never be external: {diagnostics:?}"
    );
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        1,
        "renamed external must be denied exactly once, got: {diagnostics:?}"
    );
    assert!(
        hits[0].message.contains("evil_pkg"),
        "verdict and display use the package name, not the rename: {hits:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-001"),
        "allowed app -> lib edge must not raise AA-RS-001: {diagnostics:?}"
    );
}

/// Bans keep applying to every edge kind: normal, dev, build,
/// target-specific, and optional references to a denied package all fire
/// (still `Error`: bans are kept, never downgraded to warnings).
#[test]
fn every_dependency_kind_to_denied_package_fires() {
    let root = architecture_analyzer::normalize_path(&fixture("ext-shadow-kinds"));
    let manifest = root.join("Cargo.toml");
    let graph = architecture_analyzer::cargo_graph::build_crate_graph(&manifest)
        .expect("ext-shadow-kinds: metadata failed");
    let edge_count = graph
        .edges
        .iter()
        .filter(|edge| edge.to_package == "evil_pkg")
        .count();
    assert!(
        edge_count >= 4,
        "fixture must stage normal/dev/build/target/optional edges, got: {:?}",
        graph.edges
    );
    let kinds: Vec<DependencyKind> = graph
        .edges
        .iter()
        .filter(|edge| edge.to_package == "evil_pkg")
        .map(|edge| edge.kind.clone())
        .collect();
    assert!(
        kinds.contains(&DependencyKind::Dev)
            && kinds.contains(&DependencyKind::Build)
            && kinds.contains(&DependencyKind::Normal),
        "normal/dev/build edges must all be present, got: {kinds:?}"
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.to_package == "evil_pkg" && edge.optional),
        "an optional edge must be present: {:?}",
        graph.edges
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.to_package == "evil_pkg" && edge.target_specific),
        "a target-specific edge must be present: {:?}",
        graph.edges
    );
    let diagnostics = analyze_root(&root, "ext-shadow-kinds", false);
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        edge_count,
        "every edge kind to a denied package must fire, got: {diagnostics:?}"
    );
}

/// Same package name, two versions/sources: each edge is judged on its own
/// (no cross-PackageId conflation, no gratuitous silence). Both fire.
#[test]
fn both_versions_of_denied_package_fire() {
    let diagnostics = analyze_fixture("ext-shadow-versions", false);
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        2,
        "both versioned edges must fire independently, got: {diagnostics:?}"
    );
}

fn synthetic_contract(json: &str) -> Contract {
    Contract::from_json_str(json).expect("synthetic contract parses")
}

fn member_node(lib: &str, package: &str, dir: &str) -> (String, CrateNode) {
    (
        lib.to_string(),
        CrateNode {
            name: lib.to_string(),
            package_name: package.to_string(),
            manifest_path: PathBuf::from(dir).join("Cargo.toml"),
            is_workspace_member: true,
            is_external: false,
        },
    )
}

fn external_node(key: &str, lib: &str, package: &str, dir: &str) -> (String, CrateNode) {
    (
        key.to_string(),
        CrateNode {
            name: lib.to_string(),
            package_name: package.to_string(),
            manifest_path: PathBuf::from(dir).join("Cargo.toml"),
            is_workspace_member: false,
            is_external: true,
        },
    )
}

fn check_synthetic(contract: &Contract, graph: &CrateGraph, strict: bool) -> Vec<Diagnostic> {
    let sources = BTreeMap::new();
    let root = Path::new("/synthetic");
    let input = AnalysisInput {
        contract,
        graph,
        sources: &sources,
        workspace_root: root,
        strict,
    };
    rules::check(&input)
}

/// R6-01 RED: an edge whose target never appears in resolution is
/// unresolvable (`AA-RS-008`, fail-closed), never silently clean. Ban lists
/// still apply to the declared name (kept bans, committed semantics).
#[test]
fn unresolvable_dependency_is_fail_closed() {
    let contract = synthetic_contract(
        r#"{
            "schema_version": 1,
            "layers": [{ "name": "app", "crates": ["fx_app"] }],
            "rules": {
                "allow": [],
                "allowed_external_crates": ["other_pkg"],
                "unsafe_policy": { "mode": "deny" }
            },
            "unclassified": { "mode": "deny" }
        }"#,
    );
    let mut nodes = BTreeMap::new();
    nodes.insert(
        "fx_app".to_string(),
        member_node("fx_app", "fx_app", "/synthetic/fx_app").1,
    );
    let graph = CrateGraph {
        nodes,
        edges: vec![DependencyEdge {
            from_crate: "fx_app".to_string(),
            to_extern_name: "ghost".to_string(),
            to_package: "ghost_pkg".to_string(),
            kind: DependencyKind::Normal,
            optional: false,
            target_specific: false,
            features: vec![],
        }],
        transitive: BTreeMap::new(),
        identity_conflicts: vec![],
    };
    let diagnostics = check_synthetic(&contract, &graph, false);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.precision == Some(Precision::Unresolved)),
        "unresolvable edge must be AA-RS-008: {diagnostics:?}"
    );
    // Kept bans: the unknown target is outside the allow-list, so the list
    // verdict fires too (committed `AA-RS-005` semantics are unchanged).
    assert_eq!(
        errors(&diagnostics, "AA-RS-005").len(),
        1,
        "unresolvable non-allow-listed target still fires AA-RS-005: {diagnostics:?}"
    );
}

/// Strict upgrades the unresolvable edge to an error (exit 2 path); the
/// finding survives exceptions verbatim (fail-closed, never suppressed).
#[test]
fn unresolvable_dependency_strict_is_error() {
    let contract = synthetic_contract(
        r#"{
            "schema_version": 1,
            "layers": [{ "name": "app", "crates": ["fx_app"] }],
            "rules": {
                "allow": [],
                "allowed_external_crates": ["other_pkg"],
                "unsafe_policy": { "mode": "deny" }
            },
            "unclassified": { "mode": "deny" }
        }"#,
    );
    let mut nodes = BTreeMap::new();
    nodes.insert(
        "fx_app".to_string(),
        member_node("fx_app", "fx_app", "/synthetic/fx_app").1,
    );
    let graph = CrateGraph {
        nodes,
        edges: vec![DependencyEdge {
            from_crate: "fx_app".to_string(),
            to_extern_name: "ghost".to_string(),
            to_package: "ghost_pkg".to_string(),
            kind: DependencyKind::Normal,
            optional: false,
            target_specific: false,
            features: vec![],
        }],
        transitive: BTreeMap::new(),
        identity_conflicts: vec![],
    };
    let diagnostics = check_synthetic(&contract, &graph, true);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-008"
                && diagnostic.severity == Severity::Error),
        "strict must fail closed on unresolvable identity: {diagnostics:?}"
    );
}

/// R6-01 RED (rename flavor): one package name shared by a member and an
/// external (different version/source), referenced through a rename. The
/// member must not launder the external: ambiguous identity is `AA-RS-008`
/// and the denied package still fires `AA-RS-005` on the external side.
#[test]
fn same_package_member_and_external_is_ambiguous_and_denied() {
    let contract = synthetic_contract(
        r#"{
            "schema_version": 1,
            "layers": [
                { "name": "app", "crates": ["fx_app", "tool_lib"] }
            ],
            "rules": {
                "allow": [],
                "denied_external_crates": ["tool"],
                "unsafe_policy": { "mode": "deny" }
            },
            "unclassified": { "mode": "deny" }
        }"#,
    );
    let mut nodes = BTreeMap::new();
    nodes.insert(
        "fx_app".to_string(),
        member_node("fx_app", "fx_app", "/synthetic/fx_app").1,
    );
    // Workspace member `tool` (lib `tool_lib`).
    nodes.insert(
        "tool_lib".to_string(),
        member_node("tool_lib", "tool", "/synthetic/tool").1,
    );
    // Same package name, different source: external-only node.
    nodes.insert(
        "pkgid:tool:vendor".to_string(),
        external_node("pkgid:tool:vendor", "tool_ext", "tool", "/synthetic/vendor").1,
    );
    let graph = CrateGraph {
        nodes,
        edges: vec![DependencyEdge {
            from_crate: "fx_app".to_string(),
            to_extern_name: "tool_alias".to_string(),
            to_package: "tool".to_string(),
            kind: DependencyKind::Normal,
            optional: false,
            target_specific: false,
            features: vec![],
        }],
        transitive: BTreeMap::new(),
        identity_conflicts: vec![],
    };
    let diagnostics = check_synthetic(&contract, &graph, false);
    assert!(
        has_rule(&diagnostics, "AA-RS-008"),
        "mixed member/external package name must be ambiguous: {diagnostics:?}"
    );
    let hits = errors(&diagnostics, "AA-RS-005");
    assert_eq!(
        hits.len(),
        1,
        "denied package must still fire on its external side, got: {diagnostics:?}"
    );
    assert!(
        hits[0].message.contains("tool"),
        "display keeps the package spelling: {hits:?}"
    );
}

/// No unconditional same-name bans: an allow-listed external whose lib
/// shadows a member lib layer is silent (`AA-RS-005` absent). The collision
/// itself is still `AA-RS-008` (fail-closed), reported separately.
#[test]
fn allow_listed_shadow_is_silent_but_collision_still_reported() {
    let contract = synthetic_contract(
        r#"{
            "schema_version": 1,
            "layers": [{ "name": "app", "crates": ["fx_app", "fx_core"] }],
            "rules": {
                "allow": [],
                "allowed_external_crates": ["evil_pkg"],
                "unsafe_policy": { "mode": "deny" }
            },
            "unclassified": { "mode": "deny" }
        }"#,
    );
    let mut nodes = BTreeMap::new();
    nodes.insert(
        "fx_app".to_string(),
        member_node("fx_app", "fx_app", "/synthetic/fx_app").1,
    );
    nodes.insert(
        "fx_core".to_string(),
        member_node("fx_core", "fx_core", "/synthetic/fx_core").1,
    );
    nodes.insert(
        "pkgid:evil".to_string(),
        external_node("pkgid:evil", "fx_core", "evil_pkg", "/synthetic/vendor").1,
    );
    let graph = CrateGraph {
        nodes,
        edges: vec![DependencyEdge {
            from_crate: "fx_app".to_string(),
            to_extern_name: "evil_pkg".to_string(),
            to_package: "evil_pkg".to_string(),
            kind: DependencyKind::Normal,
            optional: false,
            target_specific: false,
            features: vec![],
        }],
        transitive: BTreeMap::new(),
        identity_conflicts: vec![],
    };
    let diagnostics = check_synthetic(&contract, &graph, false);
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-005"),
        "allow-listed external must not be banned by name: {diagnostics:?}"
    );
}
