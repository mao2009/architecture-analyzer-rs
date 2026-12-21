//! Architecture-as-Code contract model.
//!
//! The contract file is the Single Source of Truth for architecture rules.
//! Unknown fields are rejected: a misconfigured contract must fail loudly,
//! never be silently ignored.
//!
//! Relationship to the C# edition (`mao2009/ArchitectureAnalyzer`,
//! contract `architecture.contract.json`, `schemaVersion` 1-5):
//! - PORT: explicit allow/deny dependency edges, banned APIs with reasons,
//!   unclassified-code policy, fail-closed validation, deterministic output.
//! - ADAPT: `namespaceRoots` prefix matching becomes `crates`/`modules` glob
//!   patterns (Rust has crates + modules, not namespaces); field names use
//!   `snake_case` per Rust convention; schema version is an integer
//!   starting at 1 for this port (C# compat note in docs).
//! - EXTEND: `unsafe_policy` and external-crate allow/deny lists (C#
//!   explicitly documents no `unsafe` coverage).
//! - DEFER: per-occurrence `exceptions` with justifications (C# schema v5),
//!   `dependencyGraph.requireAcyclic` cycle check, baseline file, SARIF.

pub mod sha256;

use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

pub const SUPPORTED_SCHEMA_VERSIONS: &[u32] = &[1];
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum ContractError {
    #[error("failed to read contract file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse contract file {path}: {source}")]
    Parse {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("unsupported schema version '{version}' (supported: {supported:?})")]
    UnsupportedVersion {
        version: String,
        supported: Vec<String>,
    },
    #[error("invalid contract: {0}")]
    Invalid(String),
}

/// Top-level architecture contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub schema_version: u32,
    #[serde(default)]
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub rules: Rules,
    #[serde(default)]
    pub unclassified: UnclassifiedPolicy,
    /// Per-occurrence exceptions with required justification (Lane D, R2).
    /// Exact rule + location tuples; analysis gaps are never suppressible.
    #[serde(default)]
    pub exceptions: Vec<Exception>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub name: String,
    #[serde(default)]
    pub crates: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default)]
    pub allow: Vec<DependencyRule>,
    #[serde(default)]
    pub deny: Vec<DependencyRule>,
    #[serde(default)]
    pub banned_apis: Vec<BannedApi>,
    #[serde(default)]
    pub denied_external_crates: Vec<String>,
    #[serde(default)]
    pub allowed_external_crates: Option<Vec<String>>,
    #[serde(default)]
    pub unsafe_policy: UnsafePolicy,
    /// External-process boundary. Absent = disabled (no process findings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_policy: Option<ProcessPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DependencyRule {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BannedApi {
    pub path: String,
    /// Layer names this ban applies to. `None`/empty = all layers.
    #[serde(default)]
    pub layers: Vec<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UnsafePolicy {
    /// How `unsafe` usage is treated: `deny` | `warn` | `allow`.
    #[serde(default = "default_unsafe_mode")]
    pub mode: String,
}

fn default_unsafe_mode() -> String {
    "warn".to_string()
}

/// Declarative boundary for external-process spawn sites
/// (`std::process::Command` / `tokio::process::Command`).
///
/// A spawn site is classified by the layer of its use site. `denied_layers`
/// wins over `allowed_layers`. `allowed_executables`, when present, further
/// restricts statically known program names. `mode` controls the severity of
/// boundary violations (`deny` = Error, `warn` = Warning); dynamic or
/// otherwise unresolvable spawn sites are always reported as `AA-RS-015`
/// (UNRESOLVED), never guessed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProcessPolicy {
    #[serde(default)]
    pub allowed_layers: Vec<String>,
    #[serde(default)]
    pub denied_layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_executables: Option<Vec<String>>,
    #[serde(default = "default_process_mode")]
    pub mode: String,
}

fn default_process_mode() -> String {
    "deny".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UnclassifiedPolicy {
    /// How code matching no layer is treated: `deny` | `warn` | `allow`.
    #[serde(default = "default_unclassified_mode")]
    pub mode: String,
}

fn default_unclassified_mode() -> String {
    "warn".to_string()
}

impl Default for UnclassifiedPolicy {
    fn default() -> Self {
        Self {
            mode: default_unclassified_mode(),
        }
    }
}

impl Contract {
    pub fn from_json_str(text: &str) -> Result<Self, ContractError> {
        // Surface unknown-schema-version early with a clear message.
        if let Ok(raw) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(v) = raw.get("schema_version").and_then(|v| v.as_u64()) {
                if !SUPPORTED_SCHEMA_VERSIONS.contains(&(v as u32)) {
                    return Err(ContractError::UnsupportedVersion {
                        version: v.to_string(),
                        supported: SUPPORTED_SCHEMA_VERSIONS
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                    });
                }
            }
        }
        let contract: Self = serde_json::from_str(text).map_err(|source| ContractError::Parse {
            path: "<input>".to_string(),
            source,
        })?;
        contract.validate()?;
        Ok(contract)
    }

    pub fn from_file(path: &Path) -> Result<Self, ContractError> {
        Self::from_file_with_digest(path).map(|(contract, _digest)| contract)
    }

    /// Load a contract and return `(contract, sha256 hex of the exact file
    /// bytes)`. The digest is evidence for COMMON-F05: a gate must compare it
    /// against an expected value pinned outside the analyzed repository.
    pub fn from_file_with_digest(path: &Path) -> Result<(Self, String), ContractError> {
        let bytes = std::fs::read(path).map_err(|source| ContractError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let digest = sha256::sha256_hex(&bytes);
        let text = String::from_utf8(bytes).map_err(|err| ContractError::Io {
            path: path.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, err),
        })?;
        let contract = Self::from_json_str(&text).map_err(|err| match err {
            ContractError::Parse { source, .. } => ContractError::Parse {
                path: path.display().to_string(),
                source,
            },
            other => other,
        })?;
        Ok((contract, digest))
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        if !SUPPORTED_SCHEMA_VERSIONS.contains(&self.schema_version) {
            return Err(ContractError::UnsupportedVersion {
                version: self.schema_version.to_string(),
                supported: SUPPORTED_SCHEMA_VERSIONS
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            });
        }
        if self.layers.is_empty() {
            return Err(ContractError::Invalid(
                "at least one layer is required".to_string(),
            ));
        }
        let mut names = std::collections::HashSet::new();
        for layer in &self.layers {
            if layer.name.trim().is_empty() {
                return Err(ContractError::Invalid(
                    "layer with empty name is not allowed".to_string(),
                ));
            }
            if !names.insert(layer.name.clone()) {
                return Err(ContractError::Invalid(format!(
                    "duplicate layer name '{}'",
                    layer.name
                )));
            }
            // A typo'd glob silently matches nothing and pushes crates into
            // `unclassified` instead of erroring: reject it here (fail-closed).
            // JSON Schema cannot express glob syntax, so the model is the gate.
            // Inverted ranges (`[z-a]`) compile in glob 0.3 but match
            // nothing (negated `[!z-a]` matches everything): both are dead
            // config, so they are rejected alongside syntax errors.
            for pattern in layer.crates.iter().chain(layer.modules.iter()) {
                if glob::Pattern::new(pattern).is_err()
                    || reversed_range_in_pattern(pattern).is_some()
                {
                    return Err(ContractError::Invalid(format!(
                        "layer '{}' has invalid glob pattern '{pattern}'",
                        layer.name
                    )));
                }
            }
        }
        let known = |name: &str| names.contains(name);
        for rule in self.rules.allow.iter().chain(self.rules.deny.iter()) {
            if !known(&rule.from) {
                return Err(ContractError::Invalid(format!(
                    "rule references unknown layer '{}' (from)",
                    rule.from
                )));
            }
            if !known(&rule.to) {
                return Err(ContractError::Invalid(format!(
                    "rule references unknown layer '{}' (to)",
                    rule.to
                )));
            }
        }
        match self.rules.unsafe_policy.mode.as_str() {
            "deny" | "warn" | "allow" => {}
            other => {
                return Err(ContractError::Invalid(format!(
                    "unknown unsafe mode '{other}' (expected deny|warn|allow)"
                )));
            }
        }
        self.validate_process_policy(&names)?;
        match self.unclassified.mode.as_str() {
            "deny" | "warn" | "allow" => {}
            other => {
                return Err(ContractError::Invalid(format!(
                    "unknown unclassified mode '{other}' (expected deny|warn|allow)"
                )));
            }
        }
        for api in &self.rules.banned_apis {
            if api.path.trim().is_empty() {
                return Err(ContractError::Invalid(
                    "banned API with empty path is not allowed".to_string(),
                ));
            }
            for layer in &api.layers {
                if !names.contains(layer) {
                    return Err(ContractError::Invalid(format!(
                        "banned API '{}' references unknown layer '{layer}'",
                        api.path
                    )));
                }
            }
        }
        // Lane D (R2): exceptions validate in their own region below.
        // Existing checks above are unchanged.
        self.validate_exceptions()?;
        Ok(())
    }

    /// Validate `rules.process_policy` (AA-F02): every referenced layer must
    /// exist, allow/deny must not overlap (deny wins, but an overlap is dead
    /// config), an enabled policy needs at least one allowed layer, and an
    /// executable allow-list, when present, must be non-empty.
    fn validate_process_policy(
        &self,
        names: &std::collections::HashSet<String>,
    ) -> Result<(), ContractError> {
        let Some(policy) = &self.rules.process_policy else {
            return Ok(());
        };
        match policy.mode.as_str() {
            "deny" | "warn" => {}
            other => {
                return Err(ContractError::Invalid(format!(
                    "unknown process policy mode '{other}' (expected deny|warn)"
                )));
            }
        }
        if policy.allowed_layers.is_empty() {
            return Err(ContractError::Invalid(
                "process policy requires at least one allowed layer".to_string(),
            ));
        }
        for layer in policy
            .allowed_layers
            .iter()
            .chain(policy.denied_layers.iter())
        {
            if !names.contains(layer) {
                return Err(ContractError::Invalid(format!(
                    "process policy references unknown layer '{layer}'"
                )));
            }
        }
        for layer in &policy.denied_layers {
            if policy.allowed_layers.contains(layer) {
                return Err(ContractError::Invalid(format!(
                    "process policy layer '{layer}' is both allowed and denied"
                )));
            }
        }
        if let Some(executables) = &policy.allowed_executables {
            if executables.is_empty() {
                return Err(ContractError::Invalid(
                    "process policy allowed_executables must not be empty when present".to_string(),
                ));
            }
            for executable in executables {
                if executable.trim().is_empty() {
                    return Err(ContractError::Invalid(
                        "process policy allowed_executables contains an empty name".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Classify a crate name into a layer via glob patterns. First match wins.
    pub fn classify_crate(&self, crate_name: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| {
            layer
                .crates
                .iter()
                .any(|pattern| glob_match(pattern, crate_name))
        })
    }

    /// Classify a module path into a layer via glob patterns. First match wins.
    pub fn classify_module(&self, module_path: &str) -> Option<&Layer> {
        self.layers.iter().find(|layer| {
            layer
                .modules
                .iter()
                .any(|pattern| glob_match(pattern, module_path))
        })
    }

    /// Is a dependency from layer `from` to layer `to` allowed?
    ///
    /// Explicit `deny` wins over `allow`. Pairs with no rule are denied
    /// (fail-closed) unless they are the same layer.
    pub fn is_layer_dependency_allowed(&self, from: &str, to: &str) -> bool {
        if from == to {
            return true;
        }
        if self
            .rules
            .deny
            .iter()
            .any(|rule| rule.from == from && rule.to == to)
        {
            return false;
        }
        self.rules
            .allow
            .iter()
            .any(|rule| rule.from == from && rule.to == to)
    }
}

/// Detect an inverted (`start > end`) `X-Y` range inside any `[...]` class
/// of `pattern`. Mirrors `glob` 0.3 bracket extraction (a `]` immediately
/// after `[` / `[!` is literal, `-` at a class edge is literal) and the
/// `parse_char_specifiers` `X-Y` grouping, so only ranges glob itself would
/// compile as `CharRange(start, end)` are examined. Returns the first
/// inverted range (`"z-a"`) for error context, or `None` when every range
/// is forward (or there is no class).
fn reversed_range_in_pattern(pattern: &str) -> Option<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '[' {
            i += 1;
            continue;
        }
        // Negated class `[!...]`: glob searches for `]` from index `i + 3`,
        // so a `]` at `i + 2` is literal content, not the terminator.
        if i + 4 <= chars.len() && chars[i + 1] == '!' {
            if let Some(j) = chars[i + 3..].iter().position(|c| *c == ']') {
                if let Some(range) = reversed_in_class(&chars[i + 2..i + 3 + j]) {
                    return Some(range);
                }
                i += j + 4;
                continue;
            }
            i += 1;
            continue;
        }
        // Plain class `[...]`: search from `i + 2` so `[]...]` keeps the
        // leading `]` as content, exactly as glob does.
        if i + 3 <= chars.len() && chars[i + 1] != '!' {
            if let Some(j) = chars[i + 2..].iter().position(|c| *c == ']') {
                if let Some(range) = reversed_in_class(&chars[i + 1..i + 2 + j]) {
                    return Some(range);
                }
                i += j + 3;
                continue;
            }
            // Unterminated: `glob::Pattern::new` reports it; not our case.
            i += 1;
            continue;
        }
        i += 1;
    }
    None
}

/// First inverted `X-Y` range in one already-extracted class body, if any.
/// Grouping mirrors glob 0.3 `parse_char_specifiers`: `X-Y` consumes three
/// chars, everything else one, so edge dashes (`[a-]`, `[-a]`) never count
/// as ranges. Comparison is by Unicode scalar value, matching glob's
/// `c >= start && c <= end` test (empty when `start > end`).
fn reversed_in_class(class: &[char]) -> Option<String> {
    let mut k = 0;
    while k + 2 < class.len() {
        if class[k + 1] == '-' {
            let (start, end) = (class[k], class[k + 2]);
            if start > end {
                return Some(format!("{start}-{end}"));
            }
            k += 3;
        } else {
            k += 1;
        }
    }
    None
}

fn glob_match(pattern: &str, text: &str) -> bool {
    if glob::Pattern::new(pattern)
        .map(|pattern| pattern.matches(text))
        .unwrap_or(false)
    {
        return true;
    }
    // Treat `-` and `_` as equivalent: Cargo package names are kebab-case
    // while `use` paths and lib target names are snake_case.
    let pattern = pattern.replace('_', "-");
    let text = text.replace('_', "-");
    glob::Pattern::new(&pattern)
        .map(|pattern| pattern.matches(&text))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> &'static str {
        r#"{
            "schema_version": 1,
            "layers": [
                {"name": "contract", "crates": ["architecture-contract"]},
                {"name": "analyzer", "crates": ["architecture-analyzer"]},
                {"name": "cli", "crates": ["cargo-architecture"]}
            ],
            "rules": {
                "allow": [{"from": "cli", "to": "analyzer"}, {"from": "analyzer", "to": "contract"}],
                "deny": [{"from": "contract", "to": "cli"}],
                "banned_apis": [],
                "denied_external_crates": [],
                "unsafe_policy": {"mode": "deny"}
            },
            "unclassified": {"mode": "deny"}
        }"#
    }

    #[test]
    fn loads_valid_contract() {
        let contract = Contract::from_json_str(sample()).unwrap();
        assert_eq!(contract.layers.len(), 3);
        assert!(contract.is_layer_dependency_allowed("cli", "analyzer"));
        assert!(!contract.is_layer_dependency_allowed("contract", "cli"));
        assert!(!contract.is_layer_dependency_allowed("cli", "contract"));
    }

    #[test]
    fn rejects_unknown_fields() {
        let bad = sample().replace(
            "\"unclassified\"",
            "\"unclassified\", \"mystery_option\": true, \"x\"",
        );
        assert!(Contract::from_json_str(&bad).is_err());
    }

    #[test]
    fn rejects_unknown_schema_version() {
        let bad = sample().replace("\"schema_version\": 1", "\"schema_version\": 99");
        let err = Contract::from_json_str(&bad).unwrap_err();
        assert!(matches!(err, ContractError::UnsupportedVersion { .. }));
    }

    #[test]
    fn rejects_unknown_layer_reference() {
        let bad = sample().replace("\"cli\", \"to\": \"analyzer\"", "\"cli\", \"to\": \"void\"");
        assert!(Contract::from_json_str(&bad).is_err());
    }

    #[test]
    fn rejects_invalid_glob_pattern() {
        let bad = sample().replace(
            "\"architecture-contract\"",
            "\"architecture-contract\", \"[\"",
        );
        assert!(Contract::from_json_str(&bad).is_err());
    }

    #[test]
    fn rejects_reversed_char_range_dead_pattern() {
        // R4/D RED: `[z-a]` compiles in glob 0.3 but matches nothing, so a
        // typo'd layer pattern would silently push crates into
        // `unclassified` instead of erroring. Fail-closed: reject at load.
        for pattern in ["[z-a]", "[b-a]", "[a-Z]", "[9-0]", "prefix-[z-a]", "[!b-a]"] {
            let bad = sample().replace("architecture-contract", pattern);
            let err = Contract::from_json_str(&bad).unwrap_err().to_string();
            assert!(
                err.contains("invalid glob"),
                "reversed range {pattern:?} must fail with an invalid-glob error, got: {err}"
            );
        }
    }

    #[test]
    fn accepts_forward_char_ranges() {
        // Forward ranges stay valid: only reversed (`start > end`) is dead.
        for pattern in ["[a-z]", "[a-c]", "[0-9]", "[A-a]", "[a-]", "[-a]"] {
            let text = sample().replace("architecture-contract", pattern);
            assert!(
                Contract::from_json_str(&text).is_ok(),
                "forward range {pattern:?} must load"
            );
        }
    }

    #[test]
    fn rejects_empty_layers() {
        let bad = r#"{"schema_version": 1, "layers": []}"#;
        assert!(Contract::from_json_str(bad).is_err());
    }
}

// Lane D (R2): per-occurrence exceptions with required justification, and
// the versioned baseline model. Appended without touching existing items:
// `Contract::validate` calls `validate_exceptions` (own region) and the
// engine suppresses only exact-match, non-gap findings.

/// Schema-independent baseline format version (`architecture.baseline.json`).
pub const BASELINE_VERSION: u32 = 1;

/// Rule IDs that `exceptions[].rule_id` may name. Unknown IDs are rejected
/// at load (fail-closed) so typos cannot silently become dead config.
/// `AA-RS-008` and `AA-RS-015` are listed as known but rejected separately:
/// gaps are never suppressible, so such an exception could never match.
pub const KNOWN_RULE_IDS: &[&str] = &[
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
];

/// A per-occurrence exception: suppresses one exact finding. Every field but
/// `reason` narrows what is suppressed; `reason` (the justification) is
/// required and non-empty. `AA-RS-008` exceptions are rejected at load
/// (fail-closed) and never suppress gaps; configuration errors are
/// `ContractError`, never diagnostics, so they never pass through suppression.
/// Suppression granularity is the whole line (`file` + `line` covers all columns).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Exception {
    pub rule_id: String,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    pub reason: String,
}

/// A captured set of known findings used to ratchet legacy violations.
/// Schema-independent: `{version, entries}` only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<BaselineEntry>,
}

/// One captured finding. `None` fields are wildcards; `Some` fields must
/// match exactly. `message`, when present, must equal the full message.
/// `AA-RS-008` entries never match (fail-closed); scope entries with `file`
/// and (`line` or `message`) for reliable ratcheting (whole-line granularity).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BaselineEntry {
    pub rule_id: String,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub message: Option<String>,
}

impl Baseline {
    pub fn from_json_str(text: &str) -> Result<Self, ContractError> {
        let baseline: Self = serde_json::from_str(text).map_err(|source| ContractError::Parse {
            path: "<input>".to_string(),
            source,
        })?;
        baseline.validate()?;
        Ok(baseline)
    }

    pub fn from_file(path: &Path) -> Result<Self, ContractError> {
        let text = std::fs::read_to_string(path).map_err(|source| ContractError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_json_str(&text).map_err(|err| match err {
            ContractError::Parse { source, .. } => ContractError::Parse {
                path: path.display().to_string(),
                source,
            },
            other => other,
        })
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        if self.version != BASELINE_VERSION {
            return Err(ContractError::Invalid(format!(
                "unsupported baseline version '{}' (expected {BASELINE_VERSION})",
                self.version
            )));
        }
        for entry in &self.entries {
            if entry.rule_id.trim().is_empty() {
                return Err(ContractError::Invalid(
                    "baseline entry with empty rule_id is not allowed".to_string(),
                ));
            }
            for field in [&entry.package, &entry.module, &entry.file, &entry.message] {
                if field
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                {
                    return Err(ContractError::Invalid(format!(
                        "baseline entry for '{}' has an empty location field",
                        entry.rule_id
                    )));
                }
            }
        }
        Ok(())
    }
}

impl Contract {
    /// Own validate region for `exceptions` (Lane D): justification is
    /// required; every narrowing field, when present, must be non-empty.
    /// Gap findings (`AA-RS-008`) are rejected here fail-closed: they are
    /// never suppressed by the engine, so such an exception could never
    /// match. Unknown rule IDs are likewise rejected so typos cannot
    /// silently become dead config.
    fn validate_exceptions(&self) -> Result<(), ContractError> {
        for exception in &self.exceptions {
            if exception.rule_id.trim().is_empty() {
                return Err(ContractError::Invalid(
                    "exception with empty rule_id is not allowed".to_string(),
                ));
            }
            if exception.rule_id == "AA-RS-008" || exception.rule_id == "AA-RS-015" {
                return Err(ContractError::Invalid(format!(
                    "exception for '{}' is not allowed: analysis gaps are never suppressible",
                    exception.rule_id
                )));
            }
            if !KNOWN_RULE_IDS.contains(&exception.rule_id.as_str()) {
                return Err(ContractError::Invalid(format!(
                    "exception references unknown rule '{}' (expected one of {})",
                    exception.rule_id,
                    KNOWN_RULE_IDS.join(", ")
                )));
            }
            if exception.reason.trim().is_empty() {
                return Err(ContractError::Invalid(format!(
                    "exception for '{}' has no justification (reason is required)",
                    exception.rule_id
                )));
            }
            for field in [&exception.package, &exception.module, &exception.file] {
                if field
                    .as_deref()
                    .is_some_and(|value| value.trim().is_empty())
                {
                    return Err(ContractError::Invalid(format!(
                        "exception for '{}' has an empty location field",
                        exception.rule_id
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod lane_d_tests {
    use super::*;

    #[test]
    fn accepts_exact_match_exception_with_reason() {
        let contract = Contract::from_json_str(
            r#"{
                "schema_version": 1,
                "layers": [{"name": "a", "crates": ["fx_a"]}],
                "rules": {"unsafe_policy": {"mode": "warn"}},
                "exceptions": [{
                    "rule_id": "AA-RS-001",
                    "package": "fx_a",
                    "reason": "Migration shim, remove by 2026-Q3."
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(contract.exceptions.len(), 1);
    }

    #[test]
    fn rejects_exception_without_justification() {
        for reason in ["", "   "] {
            let text = format!(
                r#"{{
                    "schema_version": 1,
                    "layers": [{{"name": "a", "crates": ["fx_a"]}}],
                    "rules": {{"unsafe_policy": {{"mode": "warn"}}}},
                    "exceptions": [{{"rule_id": "AA-RS-001", "reason": "{reason}"}}]
                }}"#
            );
            assert!(Contract::from_json_str(&text).is_err(), "reason={reason:?}");
        }
    }

    #[test]
    fn rejects_unknown_baseline_version() {
        let baseline = Baseline::from_json_str(r#"{"version": 99, "entries": []}"#);
        assert!(baseline.is_err());
    }

    #[test]
    fn rejects_aa_rs_008_exception_fail_closed() {
        // F-02: AA-RS-008 gaps are never suppressible, so accepting such an
        // exception would be dead config. Reject at load (fail-closed).
        let text = r#"{
            "schema_version": 1,
            "layers": [{"name": "a", "crates": ["fx_a"]}],
            "rules": {"unsafe_policy": {"mode": "warn"}},
            "exceptions": [{"rule_id": "AA-RS-008", "reason": "gap"}]
        }"#;
        let err = Contract::from_json_str(text).unwrap_err().to_string();
        assert!(
            err.contains("AA-RS-008"),
            "error must name the rejected rule: {err}"
        );
    }

    #[test]
    fn rejects_unknown_rule_id_exception() {
        // F-03: unknown rule IDs would load silently as dead exceptions.
        let text = r#"{
            "schema_version": 1,
            "layers": [{"name": "a", "crates": ["fx_a"]}],
            "rules": {"unsafe_policy": {"mode": "warn"}},
            "exceptions": [{"rule_id": "AA-RS-999", "reason": "typo"}]
        }"#;
        let err = Contract::from_json_str(text).unwrap_err().to_string();
        assert!(
            err.contains("AA-RS-999"),
            "error must name the unknown rule: {err}"
        );
    }

    #[test]
    fn accepts_known_rule_ids_including_drift_lints() {
        // Known set: AA-RS-001/002/003/004/005/006/008/009/010/011/012/013/014/015.
        // AA-RS-008 and AA-RS-015 are rejected separately (never suppressible),
        // so they are absent here; every other known ID must load.
        for rule in [
            "AA-RS-001",
            "AA-RS-002",
            "AA-RS-003",
            "AA-RS-004",
            "AA-RS-005",
            "AA-RS-006",
            "AA-RS-009",
            "AA-RS-010",
            "AA-RS-011",
            "AA-RS-012",
            "AA-RS-013",
            "AA-RS-014",
        ] {
            let text = format!(
                r#"{{
                    "schema_version": 1,
                    "layers": [{{"name": "a", "crates": ["fx_a"]}}],
                    "rules": {{"unsafe_policy": {{"mode": "warn"}}}},
                    "exceptions": [{{"rule_id": "{rule}", "reason": "reviewed"}}]
                }}"#
            );
            assert!(
                Contract::from_json_str(&text).is_ok(),
                "known rule {rule} must be accepted"
            );
        }
    }

    fn process_contract(process: &str) -> String {
        format!(
            r#"{{
                "schema_version": 1,
                "layers": [
                    {{"name": "platform", "crates": ["fx_platform"]}},
                    {{"name": "app", "crates": ["fx_app"]}}
                ],
                "rules": {{"unsafe_policy": {{"mode": "warn"}}, "process_policy": {process}}}
            }}"#
        )
    }

    #[test]
    fn accepts_valid_process_policy() {
        let contract = Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": ["platform"], "denied_layers": ["app"], "allowed_executables": ["cdrdao"], "mode": "deny"}"#,
        ))
        .unwrap();
        assert!(contract.rules.process_policy.is_some());
        // Absent policy = disabled.
        let plain = Contract::from_json_str(
            r#"{"schema_version": 1, "layers": [{"name": "a", "crates": ["fx_a"]}], "rules": {"unsafe_policy": {"mode": "warn"}}}"#,
        )
        .unwrap();
        assert!(plain.rules.process_policy.is_none());
    }

    #[test]
    fn rejects_invalid_process_policies() {
        // unknown layer
        assert!(
            Contract::from_json_str(&process_contract(r#"{"allowed_layers": ["void"]}"#)).is_err()
        );
        // allow/deny overlap
        assert!(Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": ["platform"], "denied_layers": ["platform"]}"#
        ))
        .is_err());
        // empty allowed_layers with policy enabled
        assert!(Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": [], "denied_layers": ["app"]}"#
        ))
        .is_err());
        // empty executable
        assert!(Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": ["platform"], "allowed_executables": [""]}"#
        ))
        .is_err());
        // empty executable list
        assert!(Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": ["platform"], "allowed_executables": []}"#
        ))
        .is_err());
        // unknown mode
        assert!(Contract::from_json_str(&process_contract(
            r#"{"allowed_layers": ["platform"], "mode": "allow"}"#
        ))
        .is_err());
    }

    #[test]
    fn rejects_aa_rs_015_exception_fail_closed() {
        let text = r#"{
            "schema_version": 1,
            "layers": [{"name": "a", "crates": ["fx_a"]}],
            "rules": {"unsafe_policy": {"mode": "warn"}},
            "exceptions": [{"rule_id": "AA-RS-015", "reason": "dynamic spawn"}]
        }"#;
        let err = Contract::from_json_str(text).unwrap_err().to_string();
        assert!(err.contains("AA-RS-015"), "{err}");
    }

    #[test]
    fn rejects_empty_baseline_location_fields() {
        // F-07: mirror the exception non-empty checks for baseline entries.
        for field in ["package", "module", "file", "message"] {
            let entry = format!(r#""{field}": "   ""#);
            let text = "{\"version\": 1, \"entries\": [{\"rule_id\": \"AA-RS-001\", ".to_string()
                + &entry
                + "}]}";
            assert!(
                Baseline::from_json_str(&text).is_err(),
                "baseline entry with empty {field} must be rejected"
            );
        }
    }
}
