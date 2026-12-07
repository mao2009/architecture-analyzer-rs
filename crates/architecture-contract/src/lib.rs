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
            for pattern in layer.crates.iter().chain(layer.modules.iter()) {
                if glob::Pattern::new(pattern).is_err() {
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
    fn rejects_empty_layers() {
        let bad = r#"{"schema_version": 1, "layers": []}"#;
        assert!(Contract::from_json_str(bad).is_err());
    }
}
