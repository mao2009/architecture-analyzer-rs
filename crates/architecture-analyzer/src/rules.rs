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
//! - AA-RS-011: module dependency cycle (Lane D, R2; always enforced)
//!
//! Lane D (R2) additions: module strongly-connected-component cycle
//! detection, exact-match exception suppression (never hiding AA-RS-008 or
//! configuration errors), and baseline ratcheting comparison. See
//! docs/exceptions-baseline.md.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use architecture_contract::{Baseline, BaselineEntry, Contract, Exception};

use crate::cargo_graph::{CrateGraph, CrateNode, DependencyKind};
use crate::diagnostic::{sort_diagnostics, Diagnostic, Precision, Severity};
use crate::rust_analysis::{ModuleDepKind, ProcessProgram, SourceAnalysis, UnsafeKind};

pub const RULE_CRATE_DEP: &str = "AA-RS-001";
pub const RULE_MODULE_DEP: &str = "AA-RS-002";
pub const RULE_BANNED_API: &str = "AA-RS-003";
pub const RULE_UNCLASSIFIED: &str = "AA-RS-004";
pub const RULE_EXTERNAL_CRATE: &str = "AA-RS-005";
pub const RULE_UNSAFE: &str = "AA-RS-006";
pub const RULE_UNRESOLVED: &str = "AA-RS-008";
/// Dead-exception lint (Lane D, R2): an `exceptions[]` entry that matches
/// no current finding. Warning by default, error under `--strict` (mirrors
/// drift-010 severity semantics). Uses AA-RS-012: AA-RS-009/010 belong to
/// Lane A drift, AA-RS-011 to module cycles.
pub const RULE_UNUSED_EXCEPTION: &str = "AA-RS-012";
pub const RULE_MODULE_CYCLE: &str = "AA-RS-011";
/// External-process boundary violation (AA-F02).
pub const RULE_PROCESS_BOUNDARY: &str = "AA-RS-014";
/// Unresolved process spawn site (dynamic program name or unclassified use
/// site). Never suppressible, like `AA-RS-008`.
pub const RULE_PROCESS_UNRESOLVED: &str = "AA-RS-015";

pub struct AnalysisInput<'a> {
    pub contract: &'a Contract,
    pub graph: &'a CrateGraph,
    /// Crate lib-name -> source analysis.
    pub sources: &'a BTreeMap<String, SourceAnalysis>,
    pub workspace_root: &'a Path,
    pub strict: bool,
}

/// Run all architecture rules and return deterministically ordered diagnostics.
///
/// Contract `exceptions` are applied last (exact match only, never hiding
/// `AA-RS-008`): callers see only the findings that still require action.
pub fn check(input: &AnalysisInput<'_>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    check_crate_dependencies(input, &mut diagnostics);
    check_module_dependencies(input, &mut diagnostics);
    check_banned_apis(input, &mut diagnostics);
    check_unclassified(input, &mut diagnostics);
    check_external_crates(input, &mut diagnostics);
    check_unsafe(input, &mut diagnostics);
    check_unresolved(input, &mut diagnostics);
    // R4 lane A (analysis entry): fail-closed lib-name identity collisions.
    // A same-named non-member can never hide a member (members keep the lib
    // key); the collision itself is still unresolvable identity (AA-RS-008).
    check_graph_identity(input, &mut diagnostics);
    check_module_cycles(input, &mut diagnostics);
    check_process_policy(input, &mut diagnostics);
    let unused = unused_exceptions(&diagnostics, &input.contract.exceptions);
    let mut diagnostics = apply_exceptions(&diagnostics, &input.contract.exceptions);
    for exception in unused {
        let mut diagnostic = Diagnostic::new(
            RULE_UNUSED_EXCEPTION,
            if input.strict {
                Severity::Error
            } else {
                Severity::Warning
            },
            format!(
                "exception for '{}' matches no current finding (remove it or narrow the scope)",
                exception.rule_id
            ),
        );
        diagnostic.package = exception.package.clone();
        diagnostic.module = exception.module.clone();
        diagnostic.file = exception.file.clone();
        diagnostic.line = exception.line;
        diagnostic.contract_ref = Some("exceptions".to_string());
        diagnostic.hint =
            Some("Remove the stale exception or update its location fields.".to_string());
        diagnostics.push(diagnostic);
    }
    // Contract-effectiveness (Lane A): dead policy and contradictions.
    diagnostics.extend(crate::drift::check_drift(&crate::drift::DriftInput {
        contract: input.contract,
        graph: input.graph,
        sources: input.sources,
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

pub(crate) fn layer_of_module(contract: &Contract, module: &str) -> Option<String> {
    // A `crate::path` module inherits its crate's layer when the module
    // patterns do not match: split off the head crate name and classify it.
    if let Some(layer) = contract.classify_module(module) {
        return Some(layer.name.clone());
    }
    let head = module.split("::").next().unwrap_or(module);
    layer_of_crate(contract, head)
}

/// Contract name for a crate-graph edge target (R5 AA-R5-03).
///
/// Display keeps `to_package` (package name) and `to_extern_name` (rename)
/// unchanged; layer classification uses the resolved lib target name via
/// `CrateGraph::lib_for_package` (PackageId-or-equivalent internal ID).
/// Unknown or ambiguous mappings fall back to the package name (fail-closed:
/// treated as external, never as clean internal). This fixes renames and
/// `[lib] name` mismatches (package != lib) without touching display or
/// contract spellings and without gratuitous multi-version errors.
fn contract_crate_for_edge(
    graph: &crate::cargo_graph::CrateGraph,
    edge: &crate::cargo_graph::DependencyEdge,
) -> String {
    graph
        .lib_for_package(&edge.to_package)
        .unwrap_or_else(|| edge.to_package.clone())
}

fn check_crate_dependencies(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    for edge in &input.graph.edges {
        // Dev/build edges are reported but at most as warnings: they still
        // ship code into tests/build scripts, so they are not ignored.
        let from_layer = match layer_of_crate(input.contract, &edge.from_crate) {
            Some(layer) => layer,
            None => continue, // handled by AA-RS-004
        };
        // R5 AA-R5-03: classify by resolved lib name (package != lib for
        // renames / `[lib] name`); display below still uses `to_package`.
        let contract_to = contract_crate_for_edge(input.graph, edge);
        let to_layer = match layer_of_crate(input.contract, &contract_to) {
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
        // R6-01 (issue #52): membership is a property of the resolved
        // target, never of a bare name. Every node sharing the edge's
        // package name is one resolution candidate (same name, different
        // version/source stays distinct here: conflating them would let a
        // member launder an external or vice versa).
        let matching: Vec<&CrateNode> = input
            .graph
            .nodes
            .values()
            .filter(|node| node.package_name == edge.to_package)
            .collect();
        if matching.is_empty() {
            // Declared but absent from resolution: unresolvable identity
            // (fail-closed AA-RS-008). Lists are still enforced on the
            // declared package name below (bans are kept; committed
            // `AA-RS-005` semantics for unknown names are unchanged) — the
            // AA-RS-008 records that the name alone proves nothing.
            push_unresolved_edge(
                input,
                out,
                edge,
                "target package is not present in cargo metadata resolve output",
            );
        } else {
            let member_count = matching
                .iter()
                .filter(|node| node.is_workspace_member)
                .count();
            if member_count == matching.len() {
                // Internal edge (every candidate is a member): layer rules
                // (AA-RS-001/004) own it; external lists never apply.
                continue;
            }
            if member_count > 0 {
                // Same package name on both sides (member plus external,
                // different version/source): ambiguous identity. Fail
                // closed with AA-RS-008, then still enforce the lists on
                // the external side below (silence would be fail-open).
                push_unresolved_edge(
                    input,
                    out,
                    edge,
                    "package name is shared by a workspace member and an external package",
                );
            }
            // Else: external edge (no candidate is a member). Deliberately
            // no layer classification here, separate from membership: a
            // same-lib shadow must never read as internal, even when its
            // lib matches a layer. (The lib-name collision itself is
            // AA-RS-008 via `check_graph_identity`; layer-pair rules still
            // see the edge in `check_crate_dependencies`.)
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

/// Fail-closed AA-RS-008 for an edge whose target identity cannot be pinned
/// to exactly one side (R6-01, issue #52): unresolvable in resolve output,
/// or one package name shared by a member and an external. Strict upgrades
/// to an error (exit 2); exceptions and baselines can never hide
/// `AA-RS-008`. Display keeps the package spelling; the rename (when any)
/// is recorded in evidence only.
fn push_unresolved_edge(
    input: &AnalysisInput<'_>,
    out: &mut Vec<Diagnostic>,
    edge: &crate::cargo_graph::DependencyEdge,
    detail: &str,
) {
    let mut diagnostic = Diagnostic::new(
        RULE_UNRESOLVED,
        if input.strict {
            Severity::Error
        } else {
            Severity::Warning
        },
        format!(
            "dependency '{}' of crate '{}' has ambiguous identity ({}); treating it as internal or external by name alone is not proof of conformance",
            edge.to_package, edge.from_crate, detail,
        ),
    );
    diagnostic.package = Some(edge.from_crate.clone());
    diagnostic.contract_ref = Some("graph/identity".to_string());
    diagnostic.evidence = Some(format!(
        "Cargo.toml dependency '{}' (extern name '{}', kind: {:?}{}) has no unique resolve target",
        edge.to_package,
        edge.to_extern_name,
        edge.kind,
        if edge.optional { ", optional" } else { "" },
    ));
    diagnostic.precision = Some(Precision::Unresolved);
    diagnostic.reason = Some("ambiguous-target-identity".to_string());
    diagnostic.layer = layer_of_crate(input.contract, &edge.from_crate);
    diagnostic.hint = Some(
        "Disambiguate the dependency (unique package name/version per side) so resolution identity is exact."
            .to_string(),
    );
    out.push(diagnostic);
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
            diagnostic.reason = Some(item.reason.clone());
            diagnostic.layer = layer_of_crate(input.contract, crate_name);
            diagnostic.obscured_module = item.module.clone();
            out.push(diagnostic);
        }
    }
}

/// R4 lane A (analysis entry): every lib-name collision recorded by
/// `build_crate_graph` is unresolvable identity. Strict mode upgrades to
/// errors (exit 2 via `cmd_check`); exceptions can never hide `AA-RS-008`
/// (`exception_matches`/`baseline_matches` reject it on both sides).
fn check_graph_identity(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    for conflict in &input.graph.identity_conflicts {
        let mut diagnostic = Diagnostic::new(
            RULE_UNRESOLVED,
            if input.strict {
                Severity::Error
            } else {
                Severity::Warning
            },
            format!(
                "crate lib name '{}' is shared by packages [{}]; dependency identity is ambiguous (fail-closed)",
                conflict.lib_name,
                conflict.packages.join(", "),
            ),
        );
        diagnostic.package = Some(conflict.lib_name.clone());
        diagnostic.contract_ref = Some("graph/identity".to_string());
        diagnostic.evidence = Some(format!(
            "lib '{}' provided by packages [{}]{}",
            conflict.lib_name,
            conflict.packages.join(", "),
            if conflict.member_involved {
                "; workspace member is still analyzed under this lib name"
            } else {
                ""
            },
        ));
        diagnostic.precision = Some(Precision::Unresolved);
        diagnostic.reason = Some("lib-name-collision".to_string());
        diagnostic.layer = layer_of_crate(input.contract, &conflict.lib_name);
        diagnostic.hint = Some(
            "Rename one lib target (or package) so each workspace member has a unique lib name."
                .to_string(),
        );
        out.push(diagnostic);
    }
}

/// External-process boundary check (AA-F02): every detected
/// `Command::new` site is classified by the layer of its use-site module.
/// `denied_layers` wins over `allowed_layers`; an unclassified use site is a
/// violation (fail-closed, it can never be assumed allowed). A static
/// program name is checked against `allowed_executables` when declared. A
/// dynamic/unresolvable program is reported separately as `AA-RS-015`
/// (UNRESOLVED): the command name is never guessed.
fn check_process_policy(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    let Some(policy) = &input.contract.rules.process_policy else {
        return;
    };
    for (crate_name, analysis) in input.sources {
        for spawn in &analysis.process_spawns {
            let site_layer = layer_of_module(input.contract, &spawn.from_module);
            let boundary = match site_layer.as_deref() {
                None => Some(String::from(
                    "use site matches no layer (fail-closed: an unclassified site is never allowed)",
                )),
                Some(layer) if policy.denied_layers.iter().any(|name| name == layer) => {
                    Some(format!("layer '{layer}' is explicitly denied"))
                }
                Some(layer) if !policy.allowed_layers.iter().any(|name| name == layer) => {
                    Some(format!("layer '{layer}' is not in allowed_layers"))
                }
                Some(_) => None,
            };
            let executable = match &spawn.program {
                ProcessProgram::Static(program) => policy
                    .allowed_executables
                    .as_ref()
                    .filter(|allowed| !allowed.iter().any(|name| name == program))
                    .map(|_| format!("executable '{program}' is not in allowed_executables")),
                ProcessProgram::Dynamic => None,
            };
            if let Some(detail) = boundary.or(executable) {
                let mut diagnostic = Diagnostic::new(
                    RULE_PROCESS_BOUNDARY,
                    if policy.mode == "deny" {
                        Severity::Error
                    } else {
                        Severity::Warning
                    },
                    format!(
                        "process spawn '{}' is outside the declared boundary ({detail})",
                        spawn.path
                    ),
                );
                diagnostic.package = Some(crate_name.clone());
                diagnostic.module = Some(spawn.from_module.clone());
                diagnostic.file = Some(rel(input.workspace_root, &spawn.file));
                diagnostic.line = Some(spawn.line);
                diagnostic.column = Some(spawn.column);
                diagnostic.contract_ref = Some("rules/process_policy".to_string());
                diagnostic.evidence = Some(format!(
                    "{} constructed in module '{}'",
                    spawn.path, spawn.from_module
                ));
                diagnostic.layer = site_layer.clone();
                diagnostic.hint = Some(
                    "Move the spawn site into an allowed layer or update rules/process_policy with review."
                        .to_string(),
                );
                out.push(diagnostic);
            }
            if matches!(spawn.program, ProcessProgram::Dynamic) || spawn.ambiguous {
                let (reason, detail, evidence) = if spawn.ambiguous {
                    (
                        "ambiguous-process-command",
                        "its constructor path has multiple process origins; the Command type is not guessed",
                        "first path segment is bound to more than one std/tokio process origin",
                    )
                } else {
                    (
                        "dynamic-process-program",
                        "has a dynamic program argument; the command name is not guessed and the site is not assumed allowed",
                        "program argument is not a string literal (macro, variable, or call)",
                    )
                };
                let mut diagnostic = Diagnostic::new(
                    RULE_PROCESS_UNRESOLVED,
                    if input.strict {
                        Severity::Error
                    } else {
                        Severity::Warning
                    },
                    format!("process spawn '{}' {detail}", spawn.path),
                );
                diagnostic.package = Some(crate_name.clone());
                diagnostic.module = Some(spawn.from_module.clone());
                diagnostic.file = Some(rel(input.workspace_root, &spawn.file));
                diagnostic.line = Some(spawn.line);
                diagnostic.column = Some(spawn.column);
                diagnostic.contract_ref = Some("rules/process_policy".to_string());
                diagnostic.evidence = Some(evidence.to_string());
                diagnostic.precision = Some(Precision::Unresolved);
                diagnostic.reason = Some(reason.to_string());
                diagnostic.layer = site_layer;
                diagnostic.hint = Some(
                    "Use a literal program name and an unambiguous import, or route the invocation through a reviewed, allowed helper."
                        .to_string(),
                );
                out.push(diagnostic);
            }
        }
    }
}

/// Report paths relative to the workspace root so diagnostics are reproducible
/// across machines. Falls back to the absolute path when outside the root
/// (defensive: sources always live under it).
fn rel(root: &Path, path: &Path) -> String {
    let raw = path
        .strip_prefix(root)
        .map(|relative| relative.display().to_string())
        .unwrap_or_else(|_| path.display().to_string());
    // Windows `display()` emits `\\`; diagnostics must stay portable and
    // reproducible, so normalize to forward slashes.
    raw.replace('\\', "/")
}

// Lane D (R2): module cycle detection, exception suppression, baselines.
// Appended without touching existing rule functions.

/// A finding is suppressed only when the exception matches it exactly:
/// same rule plus equality on every location field the exception sets
/// (`None` = no constraint on that dimension). Glob/prefix matching is
/// deliberately unsupported so exceptions cannot silently widen.
///
/// Fail-closed: analysis gaps (`AA-RS-008`) are never suppressed, and
/// configuration errors never reach here (they are `ContractError`, not
/// diagnostics).
pub fn apply_exceptions(diagnostics: &[Diagnostic], exceptions: &[Exception]) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .filter(|diagnostic| {
            !exceptions
                .iter()
                .any(|exception| exception_matches(exception, diagnostic))
        })
        .cloned()
        .collect()
}

/// Exceptions that match no current finding: dead policy to clean up.
/// Callers gate on this being empty; `check()` reports each entry as
/// `AA-RS-012` (Warning default, Error under strict).
pub fn unused_exceptions(diagnostics: &[Diagnostic], exceptions: &[Exception]) -> Vec<Exception> {
    exceptions
        .iter()
        .filter(|exception| {
            !diagnostics
                .iter()
                .any(|diagnostic| exception_matches(exception, diagnostic))
        })
        .cloned()
        .collect()
}

fn exception_matches(exception: &Exception, diagnostic: &Diagnostic) -> bool {
    if exception.rule_id != diagnostic.rule_id {
        return false;
    }
    if diagnostic.rule_id == RULE_UNRESOLVED || diagnostic.rule_id == RULE_PROCESS_UNRESOLVED {
        return false;
    }
    if let Some(package) = &exception.package {
        if diagnostic.package.as_ref() != Some(package) {
            return false;
        }
    }
    if let Some(module) = &exception.module {
        if diagnostic.module.as_ref() != Some(module) {
            return false;
        }
    }
    if let Some(file) = &exception.file {
        if diagnostic.file.as_ref() != Some(file) {
            return false;
        }
    }
    if let Some(line) = exception.line {
        if diagnostic.line != Some(line) {
            return false;
        }
    }
    true
}

/// Findings not captured in the baseline: these are new and must fail the
/// gate. A `None` entry field is a wildcard; `Some` fields (including
/// `message`, when present) must match exactly. `AA-RS-008` never matches
/// (fail-closed). For reliable ratcheting, scope entries with `file` and
/// (`line` or `message`); package-only entries over-suppress.
pub fn baseline_new_findings(diagnostics: &[Diagnostic], baseline: &Baseline) -> Vec<Diagnostic> {
    diagnostics
        .iter()
        .filter(|diagnostic| {
            !baseline
                .entries
                .iter()
                .any(|entry| baseline_matches(entry, diagnostic))
        })
        .cloned()
        .collect()
}

/// Baseline entries with no matching current finding: fixed or drifted
/// findings to clean out of the baseline file. `AA-RS-008` entries never
/// match, so they always report as stale (fail-closed).
pub fn baseline_stale_entries(
    diagnostics: &[Diagnostic],
    baseline: &Baseline,
) -> Vec<BaselineEntry> {
    baseline
        .entries
        .iter()
        .filter(|entry| {
            !diagnostics
                .iter()
                .any(|diagnostic| baseline_matches(entry, diagnostic))
        })
        .cloned()
        .collect()
}

fn baseline_matches(entry: &BaselineEntry, diagnostic: &Diagnostic) -> bool {
    // Fail-closed like `exception_matches`: analysis gaps are never
    // suppressible, so baseline entries NEVER match unresolved diagnostics
    // on either side.
    if entry.rule_id == RULE_UNRESOLVED
        || diagnostic.rule_id == RULE_UNRESOLVED
        || entry.rule_id == RULE_PROCESS_UNRESOLVED
        || diagnostic.rule_id == RULE_PROCESS_UNRESOLVED
    {
        return false;
    }
    if entry.rule_id != diagnostic.rule_id {
        return false;
    }
    if let Some(package) = &entry.package {
        if diagnostic.package.as_ref() != Some(package) {
            return false;
        }
    }
    if let Some(module) = &entry.module {
        if diagnostic.module.as_ref() != Some(module) {
            return false;
        }
    }
    if let Some(file) = &entry.file {
        if diagnostic.file.as_ref() != Some(file) {
            return false;
        }
    }
    if let Some(line) = entry.line {
        if diagnostic.line != Some(line) {
            return false;
        }
    }
    if let Some(message) = &entry.message {
        if diagnostic.message != *message {
            return false;
        }
    }
    true
}

/// Detect module dependency cycles (AA-RS-011) as strongly connected
/// components over `use`/`pub use` edges. Cargo forbids crate cycles, so
/// design-level cycles live at module granularity, within or across crates.
/// `mod` declarations express containment, not references, and are excluded
/// (as in AA-RS-002). Cycles are always reported: no contract toggle, no
/// exception target (exceptions could still name AA-RS-011 exactly, like any
/// other suppressible rule).
fn check_module_cycles(input: &AnalysisInput<'_>, out: &mut Vec<Diagnostic>) {
    // Deterministic adjacency: BTreeMap/BTreeSet iteration is ordered.
    let mut adjacency: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // One representative (file, line, precision) per directed edge, for
    // evidence. First sorted edge wins; sources iterate in crate order.
    let mut edge_info: BTreeMap<(String, String), (String, u32, Precision)> = BTreeMap::new();
    for (crate_name, analysis) in input.sources {
        let _ = crate_name;
        for dep in &analysis.module_dependencies {
            if dep.kind == ModuleDepKind::ModDeclaration {
                continue;
            }
            adjacency
                .entry(dep.from_module.clone())
                .or_default()
                .insert(dep.to_module.clone());
            adjacency.entry(dep.to_module.clone()).or_default();
            edge_info
                .entry((dep.from_module.clone(), dep.to_module.clone()))
                .or_insert_with(|| {
                    (
                        rel(input.workspace_root, &dep.file),
                        dep.line,
                        dep.precision,
                    )
                });
        }
    }
    for component in strongly_connected_components(&adjacency) {
        if component.len() == 1 {
            let node = &component[0];
            if !adjacency
                .get(node)
                .is_some_and(|targets| targets.contains(node))
            {
                continue;
            }
            // R5 #37: a crate-root self-reference (`fx -> fx` via
            // `pub use fx as alias;`, as in anyhow `pub use anyhow as
            // format_err;`) never leaves the crate, so there is no module
            // ordering to break: skip it instead of reporting AA-RS-011.
            // Narrowly scoped to crate roots (no `::`): submodule
            // self-loops (`fx::m -> fx::m`, pinned by `precision-cycle`
            // `selfish`) stay AA-RS-011, multi-node SCCs are untouched, and
            // SCC machinery is reused (no blanket self-edge deletion, no
            // AA-RS-011 weakening, unknowns still fail-closed elsewhere).
            if !node.contains("::") {
                continue;
            }
        }
        // Multi-node SCC, or a single node with a self-edge: a cycle.
        let mut members = component.clone();
        members.sort();
        let display = members.join(" -> ");
        let cycle = format!("{display} -> {}", members[0]);
        // Attribute the finding to the owning crate when unambiguous.
        let crates: BTreeSet<String> = members
            .iter()
            .map(|member| member.split("::").next().unwrap_or(member).to_string())
            .collect();
        let package = if crates.len() == 1 {
            crates.iter().next().cloned()
        } else {
            None
        };
        // Evidence from the lexicographically-first edge inside the cycle.
        let in_cycle = |node: &str| members.iter().any(|member| member == node);
        let first_edge = edge_info
            .keys()
            .find(|(from, to)| in_cycle(from) && in_cycle(to));
        let all_confirmed = first_edge.is_some()
            && edge_info
                .iter()
                .filter(|((from, to), _)| in_cycle(from) && in_cycle(to))
                .all(|(_, (_, _, precision))| *precision == Precision::Confirmed);
        let mut diagnostic = Diagnostic::new(
            RULE_MODULE_CYCLE,
            Severity::Error,
            format!("module dependency cycle detected: {cycle}"),
        );
        diagnostic.package = package;
        diagnostic.contract_ref = Some("dependencyGraph.requireAcyclic".to_string());
        diagnostic.evidence = Some(format!("use edges forming a cycle: {cycle}"));
        diagnostic.precision = Some(if all_confirmed {
            Precision::Confirmed
        } else {
            Precision::Potential
        });
        if let Some((from, to)) = first_edge {
            if let Some((file, line, _)) = edge_info.get(&(from.clone(), to.clone())) {
                diagnostic.file = Some(file.clone());
                diagnostic.line = Some(*line);
            }
        }
        diagnostic.hint =
            Some("Break the cycle by moving the shared items to a lower layer module.".to_string());
        out.push(diagnostic);
    }
}

/// Tarjan's strongly connected components, iterative over a sorted adjacency
/// map so output order is deterministic. Only components forming a cycle
/// (size > 1, or a self-edge) matter to the caller.
fn strongly_connected_components(
    adjacency: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<Vec<String>> {
    struct Frame<'a> {
        node: &'a str,
        neighbors: Vec<&'a str>,
    }
    let mut index_of: BTreeMap<&str, usize> = BTreeMap::new();
    let mut lowlink: BTreeMap<&str, usize> = BTreeMap::new();
    let mut on_stack: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut components: Vec<Vec<String>> = Vec::new();
    let mut next_index = 0usize;

    for root in adjacency.keys() {
        if index_of.contains_key(root.as_str()) {
            continue;
        }
        let mut call: Vec<Frame<'_>> = vec![Frame {
            node: root.as_str(),
            neighbors: adjacency
                .get(root)
                .map(|targets| targets.iter().map(String::as_str).collect())
                .unwrap_or_default(),
        }];
        index_of.insert(root.as_str(), next_index);
        lowlink.insert(root.as_str(), next_index);
        next_index += 1;
        stack.push(root.as_str());
        on_stack.insert(root.as_str());
        let mut child_positions: Vec<usize> = vec![0];
        while let Some(frame) = call.last_mut() {
            let node = frame.node;
            if child_positions.last() == Some(&frame.neighbors.len()) {
                // Done with this node: propagate to parent and maybe emit.
                let node_low = lowlink[node];
                call.pop();
                child_positions.pop();
                if let Some(parent) = call.last() {
                    let parent_node = parent.node;
                    let parent_low = lowlink[parent_node];
                    lowlink.insert(parent_node, parent_low.min(node_low));
                }
                if node_low == index_of[node] {
                    let mut component = Vec::new();
                    while let Some(member) = stack.pop() {
                        on_stack.remove(member);
                        component.push(member.to_string());
                        if member == node {
                            break;
                        }
                    }
                    component.sort();
                    components.push(component);
                }
                continue;
            }
            let position = *child_positions.last().unwrap();
            if let Some(slot) = child_positions.last_mut() {
                *slot = position + 1;
            }
            let next = frame.neighbors[position];
            if !index_of.contains_key(next) {
                index_of.insert(next, next_index);
                lowlink.insert(next, next_index);
                next_index += 1;
                stack.push(next);
                on_stack.insert(next);
                call.push(Frame {
                    node: next,
                    neighbors: adjacency
                        .get(next)
                        .map(|targets| targets.iter().map(String::as_str).collect())
                        .unwrap_or_default(),
                });
                child_positions.push(0);
            } else if on_stack.contains(next) {
                let node_low = lowlink[node];
                lowlink.insert(node, node_low.min(index_of[next]));
            }
        }
    }
    components.sort();
    components
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_uses_forward_slashes_for_portability() {
        // F-05: Windows `display()` emits `\`; diagnostics must stay
        // portable, so `rel()` normalizes to forward slashes.
        let root = Path::new("/ws");
        let with_backslash = Path::new("/ws/a\\b");
        let out = rel(root, with_backslash);
        assert!(!out.contains('\\'), "backslash leaked: {out}");
        assert_eq!(out, "a/b");
        let nested = Path::new("/ws/crates/fx_a/src/lib.rs");
        assert_eq!(rel(root, nested), "crates/fx_a/src/lib.rs");
    }
}
