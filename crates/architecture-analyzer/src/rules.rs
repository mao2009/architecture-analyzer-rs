//! Architecture rule engine.
//!
//! Rule IDs (Rust port; C# `AARC###` mapping in docs/rule-mapping.md):
//! - AA-RS-001: disallowed crate dependency (layer allow/deny)
//! - AA-RS-002: disallowed module dependency (layer allow/deny)
//! - AA-RS-003: banned API usage
//! - AA-RS-004: unclassified module (no layer matches)
//! - AA-RS-005: disallowed external crate
//! - AA-RS-006: unsafe usage violating `unsafe_policy`
//! - AA-RS-008: unresolved analysis (strict mode fail-closed)

use std::collections::BTreeMap;
use std::path::Path;

use architecture_contract::Contract;

use crate::cargo_graph::{CrateGraph, DependencyKind};
use crate::diagnostic::{sort_diagnostics, Diagnostic, Precision, Severity};
use crate::rust_analysis::{ModuleDepKind, SourceAnalysis, UnsafeKind};

pub const RULE_CRATE_DEP: &str = "AA-RS-001";
pub const RULE_MODULE_DEP: &str = "AA-RS-002";
pub const RULE_BANNED_API: &str = "AA-RS-003";
pub const RULE_UNCLASSIFIED: &str = "AA-RS-004";
pub const RULE_EXTERNAL_CRATE: &str = "AA-RS-005";
pub const RULE_UNSAFE: &str = "AA-RS-006";
pub const RULE_UNRESOLVED: &str = "AA-RS-008";

pub struct AnalysisInput<'a> {
    pub contract: &'a Contract,
    pub graph: &'a CrateGraph,
    /// Crate lib-name -> source analysis.
    pub sources: &'a BTreeMap<String, SourceAnalysis>,
    pub workspace_root: &'a Path,
    pub strict: bool,
}

/// Run all architecture rules and return deterministically ordered diagnostics.
pub fn check(input: &AnalysisInput<'_>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    check_crate_dependencies(input, &mut diagnostics);
    check_module_dependencies(input, &mut diagnostics);
    check_banned_apis(input, &mut diagnostics);
    check_unclassified(input, &mut diagnostics);
    check_external_crates(input, &mut diagnostics);
    check_unsafe(input, &mut diagnostics);
    check_unresolved(input, &mut diagnostics);
    // Contract-effectiveness (Lane A): dead policy and contradictions.
    diagnostics.extend(crate::drift::check_drift(&crate::drift::DriftInput {
        contract: input.contract,
        graph: input.graph,
        strict: input.strict,
    }));
    sort_diagnostics(&mut diagnostics);
    diagnostics
}

fn layer_of_crate(contract: &Contract, crate_name: &str) -> Option<String> {
    contract
        .classify_crate(crate_name)
        .map(|layer| layer.name.clone())
}

fn layer_of_module(contract: &Contract, module: &str) -> Option<String> {
    // A `crate::path` module inherits its crate's layer when the module
    // patterns do not match: split off the head crate name and classify it.
    if let Some(layer) = contract.classify_module(module) {
        return Some(layer.name.clone());
    }
    let head = module.split("::").next().unwrap_or(module);
    layer_of_crate(contract, head)
}

fn check_crate_dependencies(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    for edge in &input.graph.edges {
        // Dev/build edges are reported but at most as warnings: they still
        // ship code into tests/build scripts, so they are not ignored.
        let from_layer = match layer_of_crate(input.contract, &edge.from_crate) {
            Some(layer) => layer,
            None => continue, // handled by AA-RS-004
        };
        let to_layer = match layer_of_crate(input.contract, &edge.to_package) {
            Some(layer) => layer,
            // External crates are handled by AA-RS-005.
            None => continue,
        };
        if input
            .contract
            .is_layer_dependency_allowed(&from_layer, &to_layer)
        {
            continue;
        }
        let mut diagnostic = Diagnostic::new(
            RULE_CRATE_DEP,
            if edge.kind == DependencyKind::Normal {
                Severity::Error
            } else {
                Severity::Warning
            },
            format!(
                "crate '{}' ({from_layer}) must not depend on '{}' ({to_layer})",
                edge.from_crate, edge.to_package,
            ),
        );
        diagnostic.package = Some(edge.from_crate.clone());
        diagnostic.contract_ref = Some(format!("rules/deny: {from_layer} -> {to_layer}"));
        diagnostic.evidence = Some(format!(
            "Cargo.toml dependency '{}' (kind: {:?}{})",
            edge.to_package,
            edge.kind,
            if edge.optional { ", optional" } else { "" },
        ));
        diagnostic.hint = Some(format!(
            "Remove the dependency or add an explicit allow rule for {from_layer} -> {to_layer}."
        ));
        out.push(diagnostic);
    }
}

fn check_module_dependencies(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    for (crate_name, analysis) in input.sources {
        for dep in &analysis.module_dependencies {
            // `mod` declarations express containment (parent owns child),
            // not a layer reference; only `use` edges are checked here.
            if dep.kind == ModuleDepKind::ModDeclaration {
                continue;
            }
            let Some(from_layer) = layer_of_module(input.contract, &dep.from_module) else {
                continue;
            };
            let Some(to_layer) = layer_of_module(input.contract, &dep.to_module) else {
                continue;
            };
            if input
                .contract
                .is_layer_dependency_allowed(&from_layer, &to_layer)
            {
                continue;
            }
            let mut diagnostic = Diagnostic::new(
                RULE_MODULE_DEP,
                Severity::Error,
                format!(
                    "module '{}' ({from_layer}) must not depend on '{}' ({to_layer})",
                    dep.from_module, dep.to_module,
                ),
            );
            diagnostic.package = Some(crate_name.clone());
            diagnostic.module = Some(dep.from_module.clone());
            diagnostic.file = Some(rel(input.workspace_root, &dep.file));
            diagnostic.line = Some(dep.line);
            diagnostic.precision = Some(dep.precision);
            diagnostic.contract_ref = Some(format!("rules/deny: {from_layer} -> {to_layer}"));
            diagnostic.evidence = Some(format!("{:?} import of '{}'", dep.kind, dep.to_module));
            diagnostic.hint =
                Some("Move the shared item to a lower layer or invert the dependency.".to_string());
            out.push(diagnostic);
        }
    }
}

fn check_banned_apis(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    if input.contract.rules.banned_apis.is_empty() {
        return;
    }
    for (crate_name, analysis) in input.sources {
        for usage in &analysis.api_usages {
            for banned in &input.contract.rules.banned_apis {
                if !api_matches(&banned.path, &usage.path) {
                    continue;
                }
                // Per-layer bans scope on the USE SITE's layer: external
                // target paths classify to nothing, so scoping on the target
                // would silently never fire (fail-open).
                if !banned.layers.is_empty() {
                    let site_layer = layer_of_module(input.contract, &usage.from_module);
                    if !banned
                        .layers
                        .iter()
                        .any(|layer| Some(layer.as_str()) == site_layer.as_deref())
                    {
                        continue;
                    }
                }
                let mut diagnostic = Diagnostic::new(
                    RULE_BANNED_API,
                    Severity::Error,
                    format!(
                        "use of banned API '{}'{}",
                        usage.path,
                        banned
                            .reason
                            .as_ref()
                            .map(|reason| format!(": {reason}"))
                            .unwrap_or_default(),
                    ),
                );
                diagnostic.package = Some(crate_name.clone());
                diagnostic.file = Some(rel(input.workspace_root, &usage.file));
                diagnostic.line = Some(usage.line);
                diagnostic.column = Some(usage.column);
                diagnostic.contract_ref = Some(format!("rules/banned_apis: {}", banned.path));
                diagnostic.evidence = Some(format!("reference to '{}'", usage.path));
                diagnostic.hint = Some(
                    "Replace the banned API with the approved alternative (see contract reason)."
                        .to_string(),
                );
                out.push(diagnostic);
            }
        }
    }
}

/// `std::process::Command` bans `std::process::Command::new` and deeper paths.
fn api_matches(banned: &str, used: &str) -> bool {
    used == banned || used.starts_with(&format!("{banned}::"))
}

fn check_unclassified(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    let mode = input.contract.unclassified.mode.as_str();
    if mode == "allow" {
        return;
    }
    let severity = if mode == "deny" {
        Severity::Error
    } else {
        Severity::Warning
    };
    for node in input
        .graph
        .nodes
        .values()
        .filter(|node| node.is_workspace_member)
    {
        if layer_of_crate(input.contract, &node.name).is_none() {
            let mut diagnostic = Diagnostic::new(
                RULE_UNCLASSIFIED,
                severity,
                format!(
                    "crate '{}' is not assigned to any architecture layer",
                    node.name
                ),
            );
            diagnostic.package = Some(node.name.clone());
            diagnostic.contract_ref = Some("unclassified/mode".to_string());
            diagnostic.hint = Some(
                "Add a layer with a matching `crates` pattern, or set unclassified mode explicitly."
                    .to_string(),
            );
            out.push(diagnostic);
        }
    }
    for (crate_name, analysis) in input.sources {
        for module in &analysis.modules {
            if layer_of_module(input.contract, &module.path).is_none() {
                let mut diagnostic = Diagnostic::new(
                    RULE_UNCLASSIFIED,
                    severity,
                    format!(
                        "module '{}' is not assigned to any architecture layer",
                        module.path
                    ),
                );
                diagnostic.package = Some(crate_name.clone());
                diagnostic.module = Some(module.path.clone());
                diagnostic.file = Some(rel(input.workspace_root, &module.file));
                diagnostic.contract_ref = Some("unclassified/mode".to_string());
                out.push(diagnostic);
            }
        }
    }
}

fn check_external_crates(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    let rules = &input.contract.rules;
    if rules.denied_external_crates.is_empty() && rules.allowed_external_crates.is_none() {
        return;
    }
    for edge in &input.graph.edges {
        // Only external targets (no layer classification) are in scope here.
        if layer_of_crate(input.contract, &edge.to_package).is_some() {
            continue;
        }
        if input
            .graph
            .nodes
            .values()
            .any(|node| node.package_name == edge.to_package && node.is_workspace_member)
        {
            continue;
        }
        let denied = rules
            .denied_external_crates
            .iter()
            .any(|name| name == &edge.to_package);
        let not_allowed = rules
            .allowed_external_crates
            .as_ref()
            .map(|allowed| !allowed.iter().any(|name| name == &edge.to_package))
            .unwrap_or(false);
        if !denied && !not_allowed {
            continue;
        }
        let mut diagnostic = Diagnostic::new(
            RULE_EXTERNAL_CRATE,
            Severity::Error,
            format!(
                "crate '{}' must not depend on external crate '{}'",
                edge.from_crate, edge.to_package
            ),
        );
        diagnostic.package = Some(edge.from_crate.clone());
        diagnostic.contract_ref = Some("rules/external_crates".to_string());
        diagnostic.evidence = Some(format!(
            "Cargo.toml dependency '{}' (kind: {:?})",
            edge.to_package, edge.kind
        ));
        out.push(diagnostic);
    }
}

fn check_unsafe(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    let mode = input.contract.rules.unsafe_policy.mode.as_str();
    if mode == "allow" {
        return;
    }
    let severity = if mode == "deny" {
        Severity::Error
    } else {
        Severity::Warning
    };
    for (crate_name, analysis) in input.sources {
        for usage in &analysis.unsafe_usages {
            let kind = match usage.kind {
                UnsafeKind::Block => "unsafe block",
                UnsafeKind::Function => "unsafe function",
                UnsafeKind::Impl => "unsafe impl",
            };
            let mut diagnostic = Diagnostic::new(
                RULE_UNSAFE,
                severity,
                format!("{kind} is restricted by the architecture contract"),
            );
            diagnostic.package = Some(crate_name.clone());
            diagnostic.file = Some(rel(input.workspace_root, &usage.file));
            diagnostic.line = Some(usage.line);
            diagnostic.contract_ref = Some("rules/unsafe_policy".to_string());
            diagnostic.hint = Some(
                "Encapsulate the unsafe code in a reviewed abstraction or request a contract exception."
                    .to_string(),
            );
            out.push(diagnostic);
        }
    }
}

fn check_unresolved(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    for (crate_name, analysis) in input.sources {
        for item in &analysis.unresolved {
            // Normal mode: surface as warnings so gaps are visible but not
            // blocking. Strict mode: fail closed (upgraded by the caller to
            // errors; exit code 2 = analysis error).
            let mut diagnostic = Diagnostic::new(
                RULE_UNRESOLVED,
                if input.strict {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                format!(
                    "analysis of '{}' is incomplete ({}); absence of findings here is not proof of conformance",
                    item.detail, item.reason
                ),
            );
            diagnostic.package = Some(crate_name.clone());
            diagnostic.file = Some(rel(input.workspace_root, &item.file));
            if item.line > 0 {
                diagnostic.line = Some(item.line);
            }
            diagnostic.precision = Some(if item.reason == "include-macro" {
                // `include!` pulls in out-of-tree code the engine deliberately
                // does not model: UNSUPPORTED, not merely unresolved.
                Precision::Unsupported
            } else {
                Precision::Unresolved
            });
            out.push(diagnostic);
        }
    }
}

/// Report paths relative to the workspace root so diagnostics are reproducible
/// across machines. Falls back to the absolute path when outside the root
/// (defensive: sources always live under it).
fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|relative| relative.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}
