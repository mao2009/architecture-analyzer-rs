//! Common analyzer result envelope (COMMON-F01/F03/F04/F08).
//!
//! This is an *additive* machine format (`check --format json-report`). The
//! legacy human/JSON/SARIF outputs and exit codes are untouched. Field names
//! and shapes follow the shared analyzer-rs common result contract v1; this
//! module owns only the architecture-specific data (coverage of workspace
//! members, resolved HEAD, contract digest).

use std::collections::BTreeMap;

use architecture_contract::Contract;
use serde::{Deserialize, Serialize};

use crate::cargo_graph::CrateGraph;
use crate::diagnostic::{Diagnostic, Precision, Severity};
use crate::rules::RULE_UNRESOLVED;
use crate::rust_analysis::SourceAnalysis;

/// Envelope schema version. Unknown versions are rejected by the gate.
pub const REPORT_SCHEMA_VERSION: u32 = 1;

/// What the coverage counters count: one unit per workspace member crate.
pub const COVERAGE_UNIT: &str = "workspace-member-crate";

/// Execution state: did the analysis actually run?
///
/// Wire values are hyphenated (`not-applicable`), matching the shared
/// contract and the Python gate. `snake_case` here would emit
/// `not_applicable` and the gate would reject our own envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Executed,
    Skipped,
    NotApplicable,
    Error,
}

/// Quality result: does the artifact satisfy the contract?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckResult {
    Pass,
    Fail,
    NotEvaluated,
}

/// Derived one-word outcome (`PASS|FAIL|ERROR|SKIP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    #[serde(rename = "PASS")]
    Pass,
    #[serde(rename = "FAIL")]
    Fail,
    #[serde(rename = "ERROR")]
    Error,
    #[serde(rename = "SKIP")]
    Skip,
}

impl Outcome {
    /// Derive the outcome from the two independent axes (common contract §3).
    ///
    /// `executed + not-evaluated` is not in the spec table; it is mapped to
    /// `ERROR` (fail-closed) so it can never read as `PASS`.
    pub fn derive(state: State, result: CheckResult) -> Self {
        match (state, result) {
            (State::Error, _) => Outcome::Error,
            (State::Skipped, _) | (State::NotApplicable, _) => Outcome::Skip,
            (State::Executed, CheckResult::Fail) => Outcome::Fail,
            (State::Executed, CheckResult::Pass) => Outcome::Pass,
            (State::Executed, CheckResult::NotEvaluated) => Outcome::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub state: State,
    pub result: CheckResult,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

/// HEAD evidence. `requested` is an input revision; `resolved` is always the
/// full 40-hex commit SHA produced by `git rev-parse`, never caller-supplied.
/// Both are `null` when the repository has no git metadata or the revision
/// cannot be resolved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadEvidence {
    #[serde(default)]
    pub requested: Option<String>,
    #[serde(default)]
    pub resolved: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractEvidence {
    pub path: String,
    /// `sha256:<64 lowercase hex>` of the exact contract file bytes loaded.
    pub digest: String,
    /// `explicit|trusted|candidate` (see docs/common-result-contract.md).
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    pub complete: bool,
    pub analyzed_targets: u64,
    pub skipped_targets: u64,
    pub not_applicable_targets: u64,
    pub unresolved: u64,
    pub unsupported: u64,
    pub important_unresolved: u64,
    pub by_reason: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub diagnostics: u64,
    pub errors: u64,
    pub warnings: u64,
    pub notes: u64,
}

/// Normalized diagnostic shape shared by every analyzer. Legacy per-repo
/// shapes (bare JSON array, SARIF, human) are unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizedDiagnostic {
    pub rule_id: String,
    pub severity: String,
    pub message: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub precision: Option<String>,
    pub contract_ref: Option<String>,
    pub evidence: Option<String>,
}

impl From<&Diagnostic> for NormalizedDiagnostic {
    fn from(diagnostic: &Diagnostic) -> Self {
        Self {
            rule_id: diagnostic.rule_id.clone(),
            severity: severity_name(diagnostic.severity).to_string(),
            message: diagnostic.message.clone(),
            path: diagnostic.file.clone(),
            line: diagnostic.line,
            column: diagnostic.column,
            precision: diagnostic
                .precision
                .map(|precision| format!("{precision:?}").to_uppercase()),
            contract_ref: diagnostic.contract_ref.clone(),
            evidence: diagnostic.evidence.clone(),
        }
    }
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Note => "note",
    }
}

/// Adoption metrics (COMMON-F08). Local counts only; no telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metrics {
    pub duration_ms: u64,
    pub diagnostics_total: u64,
    pub by_rule: BTreeMap<String, u64>,
    pub by_severity: BTreeMap<String, u64>,
    pub unresolved_count: u64,
    pub files_analyzed: u64,
}

/// Repo-specific extension object (common contract §2 `details`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Details {
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisReport {
    pub schema_version: u32,
    pub tool: Tool,
    pub command: String,
    pub outcome: Outcome,
    pub status: Status,
    pub exit_code: i32,
    pub head: HeadEvidence,
    pub contract: ContractEvidence,
    pub coverage: Coverage,
    pub summary: Summary,
    pub diagnostics: Vec<NormalizedDiagnostic>,
    /// Measured wall time; excluded from determinism guarantees.
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
}

/// One JSONL adoption record appended by `--metrics-out` (off by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsRecord {
    pub schema_version: u32,
    pub timestamp_unix_ms: u64,
    pub head: HeadEvidence,
    pub contract_digest: String,
    pub outcome: Outcome,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub diagnostics_total: u64,
    pub by_rule: BTreeMap<String, u64>,
    pub by_severity: BTreeMap<String, u64>,
    pub unresolved_count: u64,
    pub files_analyzed: u64,
}

/// Inputs for assembling an envelope. Keeping it a struct makes the builder
/// testable without a cargo workspace.
pub struct ReportInput<'a> {
    pub tool_name: &'a str,
    pub tool_version: &'a str,
    pub command: &'a str,
    pub diagnostics: &'a [Diagnostic],
    pub coverage: Coverage,
    pub head: HeadEvidence,
    pub contract_path: &'a str,
    pub contract_digest: &'a str,
    pub contract_source: &'a str,
    pub status: Status,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub files_analyzed: u64,
}

impl ReportInput<'_> {
    pub fn outcome(&self) -> Outcome {
        Outcome::derive(self.status.state, self.status.result)
    }

    pub fn build(&self) -> AnalysisReport {
        let summary = summary(self.diagnostics);
        let metrics = self.metrics();
        AnalysisReport {
            schema_version: REPORT_SCHEMA_VERSION,
            tool: Tool {
                name: self.tool_name.to_string(),
                version: self.tool_version.to_string(),
            },
            command: self.command.to_string(),
            outcome: self.outcome(),
            status: self.status.clone(),
            exit_code: self.exit_code,
            head: self.head.clone(),
            contract: ContractEvidence {
                path: self.contract_path.to_string(),
                digest: format!("sha256:{}", self.contract_digest),
                source: self.contract_source.to_string(),
            },
            coverage: self.coverage.clone(),
            summary,
            diagnostics: self
                .diagnostics
                .iter()
                .map(NormalizedDiagnostic::from)
                .collect(),
            duration_ms: self.duration_ms,
            metrics: Some(metrics),
            details: Some(Details {
                unit: COVERAGE_UNIT.to_string(),
            }),
        }
    }

    pub fn metrics(&self) -> Metrics {
        Metrics {
            duration_ms: self.duration_ms,
            diagnostics_total: self.diagnostics.len() as u64,
            by_rule: count_by(self.diagnostics, |diagnostic| diagnostic.rule_id.clone()),
            by_severity: count_by(self.diagnostics, |diagnostic| {
                severity_name(diagnostic.severity).to_string()
            }),
            unresolved_count: self.coverage.unresolved,
            files_analyzed: self.files_analyzed,
        }
    }

    pub fn metrics_record(&self, timestamp_unix_ms: u64) -> MetricsRecord {
        let metrics = self.metrics();
        MetricsRecord {
            schema_version: REPORT_SCHEMA_VERSION,
            timestamp_unix_ms,
            head: self.head.clone(),
            contract_digest: format!("sha256:{}", self.contract_digest),
            outcome: self.outcome(),
            exit_code: self.exit_code,
            duration_ms: metrics.duration_ms,
            diagnostics_total: metrics.diagnostics_total,
            by_rule: metrics.by_rule,
            by_severity: metrics.by_severity,
            unresolved_count: metrics.unresolved_count,
            files_analyzed: metrics.files_analyzed,
        }
    }
}

fn summary(diagnostics: &[Diagnostic]) -> Summary {
    let mut summary = Summary {
        diagnostics: diagnostics.len() as u64,
        ..Summary::default()
    };
    for diagnostic in diagnostics {
        match diagnostic.severity {
            Severity::Error => summary.errors += 1,
            Severity::Warning => summary.warnings += 1,
            Severity::Note => summary.notes += 1,
        }
    }
    summary
}

fn count_by(
    diagnostics: &[Diagnostic],
    key: impl Fn(&Diagnostic) -> String,
) -> BTreeMap<String, u64> {
    let mut counts = BTreeMap::new();
    for diagnostic in diagnostics {
        *counts.entry(key(diagnostic)).or_insert(0) += 1;
    }
    counts
}

/// Aggregate coverage from the records the analysis actually produced.
pub struct CoverageInput<'a> {
    pub contract: &'a Contract,
    pub graph: &'a CrateGraph,
    pub sources: &'a BTreeMap<String, SourceAnalysis>,
    pub diagnostics: &'a [Diagnostic],
}

impl CoverageInput<'_> {
    pub fn aggregate(&self) -> Coverage {
        let mut coverage = Coverage {
            // Every workspace member node is analyzed; a member analysis
            // error aborts the run (exit 2), it is never silently skipped.
            analyzed_targets: self
                .graph
                .nodes
                .values()
                .filter(|node| node.is_workspace_member)
                .count() as u64,
            ..Coverage::default()
        };
        for diagnostic in self.diagnostics {
            if diagnostic.rule_id != RULE_UNRESOLVED {
                continue;
            }
            if let Some(reason) = &diagnostic.reason {
                *coverage.by_reason.entry(reason.clone()).or_insert(0) += 1;
            }
            match diagnostic.precision {
                Some(Precision::Unsupported) => coverage.unsupported += 1,
                Some(Precision::Unresolved) => {
                    coverage.unresolved += 1;
                    if important_unresolved(diagnostic, self.contract) {
                        coverage.important_unresolved += 1;
                    }
                }
                _ => {}
            }
        }
        coverage.complete = coverage.unresolved == 0 && coverage.unsupported == 0;
        coverage
    }
}

/// Is this unresolved record "important"?
///
/// Exact definition: an `AA-RS-008` record with `UNRESOLVED` precision is
/// important when it obscures evaluation of a declared contract boundary:
///
/// - graph-identity gaps (`lib-name-collision`, `ambiguous-target-identity`)
///   always are: a crate dependency or external-crate decision cannot be
///   evaluated for that edge; or
/// - it is a source-analysis gap and the owning crate's layer appears on
///   either side of a declared `allow`/`deny` rule, or a banned API can apply
///   to that layer, or the contract declares external-crate allow/deny lists
///   (any hidden edge could be governed by them); or
/// - the owning crate is unclassified and `unclassified.mode != "allow"`
///   (the gap could hide an unclassified subject).
///
/// Records with an unknown origin are important (fail-closed). Unsupported
/// records (`include!`) are counted separately and are not part of this
/// count.
fn important_unresolved(diagnostic: &Diagnostic, contract: &Contract) -> bool {
    let Some(reason) = diagnostic.reason.as_deref() else {
        return true;
    };
    if matches!(reason, "lib-name-collision" | "ambiguous-target-identity") {
        return true;
    }
    let Some(crate_name) = diagnostic.package.as_deref() else {
        return true;
    };
    let Some(layer) = contract.classify_crate(crate_name) else {
        return contract.unclassified.mode != "allow";
    };
    let layer = layer.name.as_str();
    let governs_edge = contract
        .rules
        .allow
        .iter()
        .chain(contract.rules.deny.iter())
        .any(|rule| rule.from == layer || rule.to == layer);
    let governs_api = contract
        .rules
        .banned_apis
        .iter()
        .any(|api| api.layers.is_empty() || api.layers.iter().any(|name| name == layer));
    let governs_external = !contract.rules.denied_external_crates.is_empty()
        || contract.rules.allowed_external_crates.is_some();
    governs_edge || governs_api || governs_external
}

/// Distinct source files the analysis touched (module/dependency/API/unsafe
/// records plus unresolved markers), as absolute paths. Derived from records,
/// never estimated.
pub fn analyzed_files(
    sources: &BTreeMap<String, SourceAnalysis>,
) -> std::collections::BTreeSet<std::path::PathBuf> {
    let mut files = std::collections::BTreeSet::new();
    for analysis in sources.values() {
        for module in &analysis.modules {
            files.insert(module.file.clone());
        }
        for dependency in &analysis.module_dependencies {
            files.insert(dependency.file.clone());
        }
        for usage in &analysis.api_usages {
            files.insert(usage.file.clone());
        }
        for usage in &analysis.unsafe_usages {
            files.insert(usage.file.clone());
        }
        for item in &analysis.unresolved {
            files.insert(item.file.clone());
        }
    }
    files
}

/// Count of [`analyzed_files`].
pub fn files_analyzed(sources: &BTreeMap<String, SourceAnalysis>) -> u64 {
    analyzed_files(sources).len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo_graph::CrateNode;
    use crate::rust_analysis::DiscoveredModule;
    use std::path::PathBuf;

    fn contract(json: &str) -> Contract {
        Contract::from_json_str(json).expect("test contract is valid")
    }

    fn graph_with_member() -> CrateGraph {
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
        graph
    }

    fn unresolved_diagnostic(reason: &str) -> Diagnostic {
        let mut diagnostic =
            Diagnostic::new(RULE_UNRESOLVED, Severity::Warning, "analysis is incomplete");
        diagnostic.package = Some("fx_app".to_string());
        diagnostic.precision = Some(Precision::Unresolved);
        diagnostic.reason = Some(reason.to_string());
        diagnostic
    }

    #[test]
    fn state_and_result_wire_values_are_hyphenated() {
        // The shared contract (and analyzer_gate.py) use `not-applicable` /
        // `not-evaluated`, never snake_case variants.
        assert_eq!(
            serde_json::to_string(&State::NotApplicable).unwrap(),
            "\"not-applicable\""
        );
        assert_eq!(
            serde_json::to_string(&State::Skipped).unwrap(),
            "\"skipped\""
        );
        assert_eq!(
            serde_json::to_string(&State::Executed).unwrap(),
            "\"executed\""
        );
        assert_eq!(serde_json::to_string(&State::Error).unwrap(), "\"error\"");
        assert_eq!(
            serde_json::to_string(&CheckResult::NotEvaluated).unwrap(),
            "\"not-evaluated\""
        );
        assert_eq!(
            serde_json::to_string(&CheckResult::Pass).unwrap(),
            "\"pass\""
        );
        assert_eq!(
            serde_json::to_string(&CheckResult::Fail).unwrap(),
            "\"fail\""
        );
    }

    #[test]
    fn outcome_derivation_is_total_and_fail_closed() {
        assert_eq!(
            Outcome::derive(State::Executed, CheckResult::Pass),
            Outcome::Pass
        );
        assert_eq!(
            Outcome::derive(State::Executed, CheckResult::Fail),
            Outcome::Fail
        );
        assert_eq!(
            Outcome::derive(State::Executed, CheckResult::NotEvaluated),
            Outcome::Error,
            "executed-but-not-evaluated must never read as PASS"
        );
        assert_eq!(
            Outcome::derive(State::Skipped, CheckResult::Pass),
            Outcome::Skip
        );
        assert_eq!(
            Outcome::derive(State::NotApplicable, CheckResult::NotEvaluated),
            Outcome::Skip
        );
        assert_eq!(
            Outcome::derive(State::Error, CheckResult::Pass),
            Outcome::Error
        );
    }

    #[test]
    fn normalized_diagnostic_maps_common_fields_and_drops_reason() {
        let mut diagnostic = Diagnostic::new("AA-RS-002", Severity::Error, "m");
        diagnostic.file = Some("src/lib.rs".to_string());
        diagnostic.line = Some(7);
        diagnostic.precision = Some(Precision::Unresolved);
        diagnostic.contract_ref = Some("rules/deny: a -> b".to_string());
        diagnostic.evidence = Some("use b".to_string());
        diagnostic.reason = Some("macro-expansion".to_string());
        let normalized = NormalizedDiagnostic::from(&diagnostic);
        assert_eq!(normalized.rule_id, "AA-RS-002");
        assert_eq!(normalized.severity, "error");
        assert_eq!(normalized.path.as_deref(), Some("src/lib.rs"));
        assert_eq!(normalized.line, Some(7));
        assert_eq!(normalized.column, None);
        assert_eq!(normalized.precision.as_deref(), Some("UNRESOLVED"));
        assert_eq!(
            normalized.contract_ref.as_deref(),
            Some("rules/deny: a -> b")
        );
        assert_eq!(normalized.evidence.as_deref(), Some("use b"));
        // `reason` is deliberately absent from the common shape.
        let json = serde_json::to_string(&normalized).unwrap();
        assert!(!json.contains("reason"), "{json}");
    }

    #[test]
    fn coverage_counts_reasons_and_important_gaps() {
        let contract = contract(
            r#"{
                "schema_version": 1,
                "layers": [{"name": "app", "crates": ["fx_app"]}],
                "rules": {"allow": [{"from": "app", "to": "app"}], "unsafe_policy": {"mode": "warn"}}
            }"#,
        );
        let graph = graph_with_member();
        let sources = BTreeMap::new();
        let diagnostics = vec![
            unresolved_diagnostic("macro-expansion"),
            unresolved_diagnostic("cfg-gated"),
            {
                let mut unsupported = unresolved_diagnostic("include-macro");
                unsupported.precision = Some(Precision::Unsupported);
                unsupported
            },
        ];
        let coverage = CoverageInput {
            contract: &contract,
            graph: &graph,
            sources: &sources,
            diagnostics: &diagnostics,
        }
        .aggregate();
        assert_eq!(coverage.analyzed_targets, 1);
        assert_eq!(coverage.skipped_targets, 0);
        assert_eq!(coverage.unresolved, 2);
        assert_eq!(coverage.unsupported, 1);
        assert_eq!(
            coverage.important_unresolved, 2,
            "app appears in a declared allow edge, so its gaps are important"
        );
        assert!(!coverage.complete);
        assert_eq!(coverage.by_reason.get("macro-expansion"), Some(&1));
        assert_eq!(coverage.by_reason.get("cfg-gated"), Some(&1));
        assert_eq!(coverage.by_reason.get("include-macro"), Some(&1));
    }

    #[test]
    fn coverage_is_zero_important_without_a_declared_boundary() {
        let contract = contract(
            r#"{
                "schema_version": 1,
                "layers": [{"name": "app", "crates": ["fx_app"]}],
                "rules": {"unsafe_policy": {"mode": "warn"}},
                "unclassified": {"mode": "allow"}
            }"#,
        );
        let graph = graph_with_member();
        let sources = BTreeMap::new();
        let diagnostics = vec![unresolved_diagnostic("macro-expansion")];
        let coverage = CoverageInput {
            contract: &contract,
            graph: &graph,
            sources: &sources,
            diagnostics: &diagnostics,
        }
        .aggregate();
        assert_eq!(coverage.unresolved, 1);
        assert_eq!(
            coverage.important_unresolved, 0,
            "no allow/deny edge, banned API, or external list governs this crate"
        );
    }

    #[test]
    fn files_analyzed_dedupes_records_by_path() {
        let mut sources = BTreeMap::new();
        let mut analysis = SourceAnalysis::default();
        analysis.modules.push(DiscoveredModule {
            path: "fx_app".to_string(),
            file: PathBuf::from("src/lib.rs"),
            is_inline: false,
        });
        analysis.modules.push(DiscoveredModule {
            path: "fx_app::inner".to_string(),
            file: PathBuf::from("src/lib.rs"),
            is_inline: true,
        });
        analysis.modules.push(DiscoveredModule {
            path: "fx_app::other".to_string(),
            file: PathBuf::from("src/other.rs"),
            is_inline: false,
        });
        sources.insert("fx_app".to_string(), analysis);
        assert_eq!(files_analyzed(&sources), 2);
    }

    #[test]
    fn report_builder_derives_summary_metrics_and_record() {
        let mut error = Diagnostic::new("AA-RS-001", Severity::Error, "e");
        error.precision = Some(Precision::Confirmed);
        let warning = Diagnostic::new("AA-RS-008", Severity::Warning, "w");
        let diagnostics = vec![error, warning];
        let digest = "b".repeat(64);
        let input = ReportInput {
            tool_name: "cargo-architecture",
            tool_version: "0.1.0",
            command: "check",
            diagnostics: &diagnostics,
            coverage: Coverage {
                unresolved: 1,
                ..Coverage::default()
            },
            head: HeadEvidence {
                requested: Some("HEAD".to_string()),
                resolved: Some("a".repeat(40)),
                base: None,
            },
            contract_path: "architecture.contract.json",
            contract_digest: digest.as_str(),
            contract_source: "candidate",
            status: Status {
                state: State::Executed,
                result: CheckResult::Fail,
                reason: None,
            },
            exit_code: 1,
            duration_ms: 5,
            files_analyzed: 3,
        };
        let report = input.build();
        assert_eq!(report.schema_version, REPORT_SCHEMA_VERSION);
        assert_eq!(report.outcome, Outcome::Fail);
        assert_eq!(report.summary.diagnostics, 2);
        assert_eq!(report.summary.errors, 1);
        assert_eq!(report.summary.warnings, 1);
        assert_eq!(report.summary.notes, 0);
        assert_eq!(report.contract.digest, format!("sha256:{}", "b".repeat(64)));
        assert_eq!(report.details.as_ref().unwrap().unit, COVERAGE_UNIT);
        let metrics = report.metrics.as_ref().unwrap();
        assert_eq!(metrics.diagnostics_total, 2);
        assert_eq!(metrics.by_rule.get("AA-RS-001"), Some(&1));
        assert_eq!(metrics.by_severity.get("error"), Some(&1));
        assert_eq!(metrics.unresolved_count, 1);
        assert_eq!(metrics.files_analyzed, 3);

        let record = input.metrics_record(42);
        assert_eq!(record.timestamp_unix_ms, 42);
        assert_eq!(record.outcome, Outcome::Fail);
        assert_eq!(record.exit_code, 1);
        assert_eq!(record.head.resolved, Some("a".repeat(40)));
        assert_eq!(record.diagnostics_total, 2);
    }

    #[test]
    fn envelope_round_trips_and_rejects_unknown_fields() {
        let digest = "c".repeat(64);
        let input = ReportInput {
            tool_name: "cargo-architecture",
            tool_version: "0.1.0",
            command: "check",
            diagnostics: &[],
            coverage: Coverage::default(),
            head: HeadEvidence::default(),
            contract_path: "architecture.contract.json",
            contract_digest: digest.as_str(),
            contract_source: "explicit",
            status: Status {
                state: State::NotApplicable,
                result: CheckResult::NotEvaluated,
                reason: Some("no workspace members".to_string()),
            },
            exit_code: 0,
            duration_ms: 0,
            files_analyzed: 0,
        };
        let report = input.build();
        assert_eq!(report.outcome, Outcome::Skip);
        let json = serde_json::to_string(&report).unwrap();
        let parsed: AnalysisReport = serde_json::from_str(&json).expect("round trip");
        assert_eq!(parsed, report);
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["surprise"] = serde_json::Value::Bool(true);
        assert!(
            serde_json::from_value::<AnalysisReport>(value).is_err(),
            "unknown fields must be rejected on input"
        );
    }
}
