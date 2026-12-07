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
}
