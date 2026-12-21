//! Diagnostic model: deterministic, reproducible architecture findings.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Precision {
    Confirmed,
    Potential,
    Unresolved,
    Unsupported,
}

/// A single architecture finding with a stable sort order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default)]
    pub precision: Option<Precision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Structured analysis-gap reason for `AA-RS-008` (copied from
    /// `UnresolvedUsage.reason` or a graph-identity token). Kept out of every
    /// legacy output (JSON/SARIF/human) so existing formats stay
    /// byte-identical; it feeds the common report's `coverage.by_reason`.
    #[serde(default, skip_serializing)]
    pub reason: Option<String>,
    /// Layer of the use site / owning crate, when the producing check knows
    /// it. Internal only (never in legacy outputs): feeds the common
    /// report's `coverage.by_layer`.
    #[serde(default, skip_serializing)]
    pub layer: Option<String>,
    /// Module whose analysis is obscured (unresolved records only). Internal
    /// only: feeds `coverage.by_module`.
    #[serde(default, skip_serializing)]
    pub obscured_module: Option<String>,
}

impl Diagnostic {
    #[allow(clippy::too_many_arguments)]
    pub fn new(rule_id: &str, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            rule_id: rule_id.to_string(),
            severity,
            message: message.into(),
            package: None,
            module: None,
            file: None,
            line: None,
            column: None,
            contract_ref: None,
            evidence: None,
            precision: Some(Precision::Confirmed),
            hint: None,
            reason: None,
            layer: None,
            obscured_module: None,
        }
    }

    pub fn sort_key(&self) -> (String, String, u32, u32, String) {
        (
            self.rule_id.clone(),
            self.file.clone().unwrap_or_default(),
            self.line.unwrap_or(0),
            self.column.unwrap_or(0),
            self.message.clone(),
        )
    }
}

impl PartialOrd for Diagnostic {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Diagnostic {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl Eq for Diagnostic {}

/// Sort diagnostics deterministically for reproducible output.
pub fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort();
}

// --- R3 lane B: canonical rule registry (own region). ---
//
// One entry per implemented rule ID: AA-RS-001-006,008-013 (AA-RS-007 is
// intentionally unassigned). Titles and descriptions mirror the checks in
// `rules`/`drift`; this table introduces no new detection behavior.
// `default_severity` is the non-strict severity: rules whose severity
// follows contract mode or `--strict` (004, 006, 008, 010, 012) list their
// default (warning) here; callers still compute the effective severity.

/// Canonical metadata for one implemented rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub default_severity: Severity,
    pub description: &'static str,
}

/// Canonical rule registry: ID, title, default severity, description.
/// Sorted by ID. SARIF `ruleDescriptors` in the CLI are generated from
/// this table so descriptors can never drift from the engine.
pub const RULE_REGISTRY: &[RuleInfo] = &[
    RuleInfo {
        id: "AA-RS-001",
        title: "Disallowed crate dependency",
        default_severity: Severity::Error,
        description: "A crate depends on another crate across a layer boundary the contract does not allow.",
    },
    RuleInfo {
        id: "AA-RS-002",
        title: "Disallowed module dependency",
        default_severity: Severity::Error,
        description: "A module imports another module across a layer boundary the contract does not allow.",
    },
    RuleInfo {
        id: "AA-RS-003",
        title: "Banned API usage",
        default_severity: Severity::Error,
        description: "Source code references an API path listed under contract rules/banned_apis.",
    },
    RuleInfo {
        id: "AA-RS-004",
        title: "Unclassified crate or module",
        default_severity: Severity::Warning,
        description: "A crate or module matches no declared layer (see contract unclassified/mode).",
    },
    RuleInfo {
        id: "AA-RS-005",
        title: "Disallowed external crate",
        default_severity: Severity::Error,
        description: "A crate depends on a third-party crate forbidden by the contract external-crate lists.",
    },
    RuleInfo {
        id: "AA-RS-006",
        title: "Unsafe usage restricted by policy",
        default_severity: Severity::Warning,
        description: "An unsafe block, function, or impl is restricted by contract rules/unsafe_policy.",
    },
    RuleInfo {
        id: "AA-RS-008",
        title: "Unresolved (incomplete) analysis",
        default_severity: Severity::Warning,
        description: "Analysis of a file or item is incomplete; absence of findings there proves nothing (fail-closed).",
    },
    RuleInfo {
        id: "AA-RS-009",
        title: "Contract contradiction",
        default_severity: Severity::Error,
        description: "The contract disagrees with itself (allow vs deny overlap, self-deny, or dangling layer reference).",
    },
    RuleInfo {
        id: "AA-RS-010",
        title: "Dead policy",
        default_severity: Severity::Warning,
        description: "An allow rule never matches an observed dependency (warning; error under --strict).",
    },
    RuleInfo {
        id: "AA-RS-011",
        title: "Module dependency cycle",
        default_severity: Severity::Error,
        description: "Module dependencies form a cycle (strongly connected component over use edges).",
    },
    RuleInfo {
        id: "AA-RS-012",
        title: "Unused exception",
        default_severity: Severity::Warning,
        description: "An exceptions[] entry matches no current finding (warning; error under --strict).",
    },
    RuleInfo {
        id: "AA-RS-013",
        title: "Contract tampering (weakened rules)",
        default_severity: Severity::Warning,
        description: "The candidate contract weakens enforcement versus the trusted baseline (removed deny, widened allow, hollowed layer, added exception, regenerated baseline, disabled strict); error under --strict.",
    },
    RuleInfo {
        id: "AA-RS-014",
        title: "Process spawn outside the allowed boundary",
        default_severity: Severity::Error,
        description: "A `Command::new` use site is in a layer the contract's process_policy does not allow (or explicitly denies), or names an executable outside allowed_executables.",
    },
    RuleInfo {
        id: "AA-RS-015",
        title: "Unresolved process spawn site",
        default_severity: Severity::Warning,
        description: "A process spawn site's program name or layer cannot be resolved; it is never guessed and never silently allowed (UNRESOLVED, error under --strict).",
    },
];

/// Look up canonical metadata for a rule ID.
pub fn rule_info(rule_id: &str) -> Option<&'static RuleInfo> {
    RULE_REGISTRY.iter().find(|rule| rule.id == rule_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordering_is_deterministic() {
        let mut diagnostics = vec![
            Diagnostic::new("AA-RS-002", Severity::Error, "b"),
            Diagnostic::new("AA-RS-001", Severity::Error, "a"),
        ];
        sort_diagnostics(&mut diagnostics);
        assert_eq!(diagnostics[0].rule_id, "AA-RS-001");
    }

    #[test]
    fn rule_registry_ids_are_unique_sorted_and_complete() {
        // R3 lane B: canonical registry must list exactly
        // AA-RS-001-006,008-015 once each, sorted, with non-empty
        // title/description (AA-RS-007 stays unassigned).
        let ids: Vec<&str> = RULE_REGISTRY.iter().map(|rule| rule.id).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted, "registry must be sorted by ID");
        let unique: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "registry IDs must be unique");
        assert_eq!(
            ids,
            vec![
                "AA-RS-001",
                "AA-RS-002",
                "AA-RS-003",
                "AA-RS-004",
                "AA-RS-005",
                "AA-RS-006",
                "AA-RS-008",
                "AA-RS-009",
                "AA-RS-010",
                "AA-RS-011",
                "AA-RS-012",
                "AA-RS-013",
                "AA-RS-014",
                "AA-RS-015",
            ]
        );
        for rule in RULE_REGISTRY {
            assert!(!rule.title.is_empty(), "empty title for {}", rule.id);
            assert!(
                !rule.description.is_empty(),
                "empty description for {}",
                rule.id
            );
            assert!(rule_info(rule.id).is_some());
        }
        assert!(rule_info("AA-RS-007").is_none());
        assert!(rule_info("AA-RS-999").is_none());
    }
}
