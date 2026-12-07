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
