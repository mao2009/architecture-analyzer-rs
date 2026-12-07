//! Schema/model consistency: every committed example contract must validate
//! against the JSON Schema, and the schema must reject what the model rejects.

use std::path::Path;

use architecture_contract::Contract;

fn schema() -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/architecture-contract.schema.json");
    let text = std::fs::read_to_string(&path).expect("schema file exists");
    serde_json::from_str(&text).expect("schema is valid JSON")
}

fn validate(contract: &serde_json::Value) -> Result<(), String> {
    let schema = schema();
    let validator = jsonschema::validator_for(&schema).map_err(|error| error.to_string())?;
    if validator.is_valid(contract) {
        Ok(())
    } else {
        Err(validator
            .iter_errors(contract)
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

fn example_contracts() -> Vec<serde_json::Value> {
    // Keep in sync with tests/fixtures/* and the repo's own contract.
    let mut files: Vec<String> =
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"))
            .expect("fixtures dir exists")
            .filter_map(|entry| entry.ok())
            .map(|entry| {
                entry
                    .path()
                    .join("architecture.contract.json")
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|path| Path::new(path).exists())
            .collect();
    files.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../architecture.contract.json")
            .to_string_lossy()
            .into_owned(),
    );
    files
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path).expect("contract readable");
            serde_json::from_str(&text).expect("contract is valid JSON")
        })
        .collect()
}

#[test]
fn schema_and_model_agree_on_all_committed_contracts() {
    // The strong property: schema and model accept/reject the same files.
    for contract in example_contracts() {
        let text = serde_json::to_string(&contract).unwrap();
        assert_eq!(
            validate(&contract).is_ok(),
            Contract::from_json_str(&text).is_ok(),
            "schema/model disagreement on {text}"
        );
    }
}

#[test]
fn schema_and_model_agree_on_invalid_contracts() {
    // Unknown property: both layers reject.
    let bad = serde_json::json!({
        "schema_version": 1,
        "layers": [{"name": "a"}],
        "bogus_future_option": true
    });
    assert!(validate(&bad).is_err());
    assert!(Contract::from_json_str(&bad.to_string()).is_err());

    // Unknown schema version: both layers reject.
    let bad = serde_json::json!({
        "schema_version": 99,
        "layers": [{"name": "a"}]
    });
    assert!(validate(&bad).is_err());
    assert!(Contract::from_json_str(&bad.to_string()).is_err());

    // Empty layers: schema (minItems) and model agree on rejection.
    let bad = serde_json::json!({"schema_version": 1, "layers": []});
    assert!(validate(&bad).is_err());
    assert!(Contract::from_json_str(&bad.to_string()).is_err());

    // Whitespace-only layer name: schema (pattern) and model (trim) agree.
    let bad = serde_json::json!({
        "schema_version": 1,
        "layers": [{"name": "   "}]
    });
    assert!(validate(&bad).is_err());
    assert!(Contract::from_json_str(&bad.to_string()).is_err());
    // NOTE: glob syntax (e.g. `"crates": ["["`) is model-enforced only:
    // JSON Schema cannot express glob validity. Covered by the model unit test
    // `rejects_invalid_glob_pattern`, not by the agreement battery.
}

// Lane A (R2, issue #2) drift fixtures: contradictions and dead policy are
// analysis-level findings (AA-RS-009/AA-RS-010), never parse-level rejections,
// so schema and model must both accept these contracts.
fn drift_fixture(name: &str) -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
        .join("architecture.contract.json");
    let text = std::fs::read_to_string(&path).expect("drift fixture readable");
    serde_json::from_str(&text).expect("drift fixture is valid JSON")
}

#[test]
fn drift_fixture_contracts_are_accepted_by_schema_and_model() {
    for name in ["drift-clean", "drift-dead-allow", "drift-contradiction"] {
        let contract = drift_fixture(name);
        let text = serde_json::to_string(&contract).unwrap();
        assert!(
            validate(&contract).is_ok(),
            "{name}: schema must accept drift fixture"
        );
        assert!(
            Contract::from_json_str(&text).is_ok(),
            "{name}: model must accept drift fixture"
        );
    }
}

#[test]
fn contradictory_rules_are_not_parse_errors() {
    // An allow/deny overlap means the contract disagrees with itself, but it
    // is still well-formed: `AA-RS-009` drift analysis owns the contradiction,
    // not parsing or validation.
    let contract = drift_fixture("drift-contradiction");
    let text = serde_json::to_string(&contract).unwrap();
    let parsed = Contract::from_json_str(&text).expect("contradiction still parses");
    assert!(parsed
        .rules
        .allow
        .iter()
        .any(|rule| rule.from == "app" && rule.to == "core"));
    assert!(parsed
        .rules
        .deny
        .iter()
        .any(|rule| rule.from == "app" && rule.to == "core"));
}
