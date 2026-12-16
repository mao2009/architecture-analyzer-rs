//! Contract drift detection: dead policy and contradiction checks.
//!
//! Lane A (R2, GitHub issue #2) owns this file. It is wired into the engine
//! via `lib.rs` (`pub mod drift`) and `rules::check` (see the call site).
//! Tests import it as `architecture_analyzer::drift::...`, so intra-crate
//! paths use `crate::` in the usual way.
//!
//! Rule IDs:
//! - `AA-RS-009` (contradiction, always `Error`): the contract disagrees
//!   with itself and cannot mean what it says.
//! - `AA-RS-010` (dead policy, `Warning`, `Error` under `strict`): a
//!   permission that never matches anything observed and silently rots.
//!
//! Fail-closed: dangling layer references (possible on programmatically
//! built contracts that bypass `Contract::validate`) are reported as
//! `AA-RS-009` errors, never silently passed. An empty dependency graph
//! never reads as clean: every non-implicit `allow` is reported dead.

use std::collections::{BTreeMap, BTreeSet};

use crate::cargo_graph::CrateGraph;
use crate::diagnostic::{sort_diagnostics, Diagnostic, Severity};
use crate::rules::layer_of_module;
use crate::rust_analysis::{ModuleDepKind, SourceAnalysis};
use architecture_contract::Contract;

/// The contract contradicts itself (allow vs deny, self-deny, external
/// allow vs deny, or a dangling layer reference). Always an error.
pub const RULE_CONTRADICTION: &str = "AA-RS-009";
/// A permission that never matches an observed dependency (or is redundant).
/// Warning by default, error under `strict`.
pub const RULE_DEAD_POLICY: &str = "AA-RS-010";

/// Alias so path-loaded integration tests can name the finding type without
/// reaching into `architecture_analyzer::diagnostic` directly.
pub type DriftDiagnostic = Diagnostic;

/// Inputs for drift analysis.
pub struct DriftInput<'a> {
    pub contract: &'a Contract,
    pub graph: &'a CrateGraph,
    /// Crate lib-name -> source analysis. Module-level `use`/`pub use` edges
    /// are part of the policy surface AA-RS-002 enforces, so dead-policy
    /// analysis must observe them too (a modules-only layer can never appear
    /// as the source of a crate-graph edge).
    pub sources: &'a BTreeMap<String, SourceAnalysis>,
    pub strict: bool,
}

/// Check the contract for contradictions (`AA-RS-009`) and dead policy
/// (`AA-RS-010`). Returns deterministically ordered diagnostics.
pub fn check_drift(input: &DriftInput<'_>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    // Contradictions first: a contradicted `allow` is misleading, not merely
    // unused, so it is excluded from dead-policy analysis below.
    let contradicted = check_contradictions(input, &mut diagnostics);
    check_dead_policy(input, &contradicted, &mut diagnostics);
    sort_diagnostics(&mut diagnostics);
    diagnostics
}

/// Layer pairs `(from, to)` whose `allow` entry is contradicted and must be
/// excluded from dead-policy analysis.
type ContradictedPairs = BTreeSet<(String, String)>;

fn check_contradictions(input: &DriftInput<'_>, out: &mut Vec<Diagnostic>) -> ContradictedPairs {
    let mut contradicted = ContradictedPairs::new();
    let known: BTreeSet<&str> = input
        .contract
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();

    // Dangling references first (fail-closed): a rule naming a layer that
    // does not exist can never match and must not pass silently.
    for rule in input
        .contract
        .rules
        .allow
        .iter()
        .chain(input.contract.rules.deny.iter())
    {
        for endpoint in [&rule.from, &rule.to] {
            if !known.contains(endpoint.as_str()) {
                out.push(contradiction(
                    format!(
                        "rule '{}' -> '{}' references unknown layer '{endpoint}'",
                        rule.from, rule.to
                    ),
                    format!("rules: {} -> {}", rule.from, rule.to),
                    "Fix the layer name or declare the missing layer.".to_string(),
                ));
            }
        }
    }

    // Explicit `deny` wins over `allow` for the same pair (see
    // `Contract::is_layer_dependency_allowed`), so listing both makes the
    // `allow` actively misleading: a contradiction, not belt-and-braces.
    let denied: BTreeSet<(&str, &str)> = input
        .contract
        .rules
        .deny
        .iter()
        .map(|rule| (rule.from.as_str(), rule.to.as_str()))
        .collect();
    let mut reported_overlap = BTreeSet::new();
    for rule in &input.contract.rules.allow {
        if !known.contains(rule.from.as_str()) || !known.contains(rule.to.as_str()) {
            contradicted.insert((rule.from.clone(), rule.to.clone()));
            continue;
        }
        if denied.contains(&(rule.from.as_str(), rule.to.as_str()))
            && reported_overlap.insert((rule.from.clone(), rule.to.clone()))
        {
            contradicted.insert((rule.from.clone(), rule.to.clone()));
            out.push(contradiction(
                format!(
                    "contradictory rules for '{}' -> '{}': explicitly allowed and denied (deny wins, so the allow is misleading)",
                    rule.from, rule.to
                ),
                format!("rules/allow+deny: {} -> {}", rule.from, rule.to),
                format!(
                    "Remove either the allow or the deny rule for {} -> {}.",
                    rule.from, rule.to
                ),
            ));
        }
    }
    // Deny entries that overlap via unknown layers were already reported
    // above; still mark them contradicted so dead-policy stays quiet.
    for rule in &input.contract.rules.deny {
        if !known.contains(rule.from.as_str()) || !known.contains(rule.to.as_str()) {
            contradicted.insert((rule.from.clone(), rule.to.clone()));
        }
    }

    // Same-layer references are always allowed, so an explicit self-deny can
    // never be satisfied.
    for rule in &input.contract.rules.deny {
        if rule.from == rule.to && known.contains(rule.from.as_str()) {
            contradicted.insert((rule.from.clone(), rule.to.clone()));
            out.push(contradiction(
                format!(
                    "deny rule '{}' -> '{}' contradicts the built-in same-layer allow",
                    rule.from, rule.to
                ),
                format!("rules/deny: {} -> {}", rule.from, rule.to),
                "Remove the self-deny: references within one layer are always allowed.".to_string(),
            ));
        }
    }

    // An external crate that is both denied and allow-listed is denied in
    // practice (deny wins), so the allow-list entry misleads.
    if let Some(allowed) = input.contract.rules.allowed_external_crates.as_ref() {
        let allowed_set: BTreeSet<&str> = allowed.iter().map(String::as_str).collect();
        for denied_crate in &input.contract.rules.denied_external_crates {
            if allowed_set.contains(denied_crate.as_str()) {
                out.push(contradiction(
                    format!(
                        "external crate '{denied_crate}' is both denied and allow-listed (deny wins, so the allow-list entry is misleading)"
                    ),
                    "rules/external_crates".to_string(),
                    format!(
                        "Remove '{denied_crate}' from either denied_external_crates or allowed_external_crates."
                    ),
                ));
            }
        }
    }

    contradicted
}

fn check_dead_policy(
    input: &DriftInput<'_>,
    contradicted: &ContradictedPairs,
    out: &mut Vec<Diagnostic>,
) {
    let observed = observed_layer_pairs(input);
    let mut seen_allow = BTreeSet::new();
    for rule in &input.contract.rules.allow {
        let pair = (rule.from.clone(), rule.to.clone());
        if contradicted.contains(&pair) {
            continue;
        }
        // A duplicated permission adds nothing over its first copy.
        if !seen_allow.insert(pair.clone()) {
            out.push(dead_policy(
                format!(
                    "duplicate allow rule '{}' -> '{}' adds nothing over its first copy",
                    rule.from, rule.to
                ),
                format!("rules/allow: {} -> {}", rule.from, rule.to),
                "Remove the duplicate allow rule.".to_string(),
                input.strict,
            ));
            continue;
        }
        // Same-layer references need no permission: always allowed.
        if rule.from == rule.to {
            out.push(dead_policy(
                format!(
                    "allow rule '{}' -> '{}' is redundant: references within one layer are always allowed",
                    rule.from, rule.to
                ),
                format!("rules/allow: {} -> {}", rule.from, rule.to),
                "Remove the redundant self-allow rule.".to_string(),
                input.strict,
            ));
            continue;
        }
        if !observed.contains(&pair) {
            out.push(dead_policy(
                format!(
                    "allow rule '{}' -> '{}' never matches an observed dependency (dead policy)",
                    rule.from, rule.to
                ),
                format!("rules/allow: {} -> {}", rule.from, rule.to),
                "Remove the rule or add the intended dependency. Run with strict mode to fail on drift."
                    .to_string(),
                input.strict,
            ));
        }
    }
}

/// Layer pairs with at least one observed dependency: a workspace-member
/// crate edge or a module-level `use`/`pub use` edge. Only `Normal`, `Dev`,
/// and `Build` crate edges declared in member manifests count: an `allow`
/// exercised even by a dev-dependency is still exercised.
fn observed_layer_pairs(input: &DriftInput<'_>) -> BTreeSet<(String, String)> {
    // Package name -> lib (node) name, so manifest `to_package` values with
    // kebab-case resolve to the same layer as their `use` paths.
    let mut package_to_node: BTreeMap<&str, &str> = BTreeMap::new();
    for node in input.graph.nodes.values() {
        package_to_node.insert(node.package_name.as_str(), node.name.as_str());
    }
    let mut observed = BTreeSet::new();
    for edge in &input.graph.edges {
        let Some(from_node) = input.graph.nodes.get(&edge.from_crate) else {
            continue;
        };
        if !from_node.is_workspace_member {
            continue;
        }
        let Some(from_layer) = input
            .contract
            .classify_crate(&from_node.name)
            .map(|layer| layer.name.clone())
        else {
            continue;
        };
        let target_lib = package_to_node
            .get(edge.to_package.as_str())
            .copied()
            .unwrap_or(edge.to_package.as_str());
        let Some(to_layer) = input
            .contract
            .classify_crate(target_lib)
            .map(|layer| layer.name.clone())
        else {
            // External or unclassified targets are not layer pairs; they are
            // covered by AA-RS-004/AA-RS-005, never by allow/deny drift.
            continue;
        };
        observed.insert((from_layer, to_layer));
    }
    // Module-level edges complete the picture: AA-RS-002 enforces allow/deny
    // on `use`/`pub use` dependencies, so a permission exercised only through
    // modules must not read as dead. Both ends are classified with the same
    // `layer_of_module` logic AA-RS-002 uses, and `mod` declarations are
    // excluded there too (containment, not a layer reference).
    for analysis in input.sources.values() {
        for dep in &analysis.module_dependencies {
            if dep.kind == ModuleDepKind::ModDeclaration {
                continue;
            }
            let Some(from_layer) = layer_of_module(input.contract, &dep.from_module) else {
                continue;
            };
            let Some(to_layer) = layer_of_module(input.contract, &dep.to_module) else {
                continue;
            };
            observed.insert((from_layer, to_layer));
        }
    }
    observed
}

fn contradiction(message: String, contract_ref: String, hint: String) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(RULE_CONTRADICTION, Severity::Error, message);
    diagnostic.contract_ref = Some(contract_ref);
    diagnostic.hint = Some(hint);
    diagnostic
}

fn dead_policy(message: String, contract_ref: String, hint: String, strict: bool) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(
        RULE_DEAD_POLICY,
        if strict {
            Severity::Error
        } else {
            Severity::Warning
        },
        message,
    );
    diagnostic.contract_ref = Some(contract_ref);
    diagnostic.hint = Some(hint);
    diagnostic
}
