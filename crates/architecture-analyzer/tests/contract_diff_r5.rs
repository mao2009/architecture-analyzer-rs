//! Contract-diff R5 hardening tests (Lane B).
//!
//! - AA-R5-01: layer `Vec` order feeds first-match-wins classification
//!   (`Contract::classify_crate` / `classify_module`), so a layer reorder is
//!   needs-review (`AA-RS-013`), while order inside order-independent sets
//!   (intra-layer patterns, allow/deny/banned lists) stays clean.
//! - AA-R5-02: classification-changing additions are needs-review: a new
//!   pattern on an existing layer, or a new layer (leading or trailing),
//!   can shadow later layers or absorb unclassified crates. Deletions stay
//!   weakening; pure strengthening stays clean.
//! - AA-R5-04: baseline/exception comparison uses structured (typed-tuple)
//!   keys with matcher semantics: `None` (wildcard) and `Some("")` are
//!   distinct states, and field values containing a separator can never
//!   collide across fields.

use std::path::{Path, PathBuf};

use architecture_analyzer::contract_diff::{
    check_baseline_tamper, check_contract_tamper, diff_baselines, diff_contracts, DiffClass,
    RULE_CONTRACT_TAMPER,
};
use architecture_contract::{Baseline, BaselineEntry, Contract, Exception};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn load_contract(dir: &Path, file: &str) -> Contract {
    let path = dir.join(file);
    Contract::from_file(&path)
        .unwrap_or_else(|error| panic!("{}: invalid contract: {error}", path.display()))
}

fn trusted_and_candidate(name: &str) -> (Contract, Contract) {
    let dir = fixture(name);
    (
        load_contract(&dir, "trusted.contract.json"),
        load_contract(&dir, "candidate.contract.json"),
    )
}

fn trusted_and_ok(name: &str) -> (Contract, Contract) {
    let dir = fixture(name);
    (
        load_contract(&dir, "trusted.contract.json"),
        load_contract(&dir, "candidate-ok.contract.json"),
    )
}

fn has_tamper(diagnostics: &[architecture_analyzer::diagnostic::Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.rule_id == RULE_CONTRACT_TAMPER)
}

fn is_clean(contract: &Contract, candidate: &Contract) -> bool {
    check_contract_tamper(contract, candidate, false).is_empty()
        && check_contract_tamper(contract, candidate, true).is_empty()
}

// ---------------------------------------------------------------------------
// AA-R5-01: layer order vs order-independent sets
// ---------------------------------------------------------------------------

#[test]
fn r5_duplicate_pattern_reorder_is_weakening() {
    // `fx_shared` lives in both layers: swapping layer order flips the
    // first-match winner, so classification changes.
    let (trusted, candidate) = trusted_and_candidate("tamper-r5-layer-reorder");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "duplicate-pattern reorder must be weakening: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, true
    )));
    // Passing pair: identical contracts are clean.
    let (trusted, ok) = trusted_and_ok("tamper-r5-layer-reorder");
    assert_eq!(diff_contracts(&trusted, &ok).class, DiffClass::Neutral);
    assert!(is_clean(&trusted, &ok));
}

#[test]
fn r5_disjoint_layer_reorder_needs_review() {
    // Conservative without a glob-inclusion engine: even with disjoint
    // pattern strings, overlap via globs (`fx_*` vs `fx_app`) cannot be
    // ruled out syntactically, so any layer reorder is needs-review.
    let dir = fixture("tamper-r5-layer-addition");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut reordered = trusted.clone();
    reordered.layers.reverse();
    let diff = diff_contracts(&trusted, &reordered);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "layer reorder must be needs-review without an inclusion engine: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &reordered, false
    )));
}

#[test]
fn r5_intra_layer_set_reorder_is_clean() {
    // Order *inside* a layer is an order-independent set (`any` match):
    // shuffling it changes no classification.
    let (trusted, _) = trusted_and_candidate("tamper-r5-layer-reorder");
    let mut reordered = trusted.clone();
    for layer in &mut reordered.layers {
        layer.crates.reverse();
        layer.modules.reverse();
    }
    // Add a second pattern so the reversal is non-trivial.
    reordered.layers[0].modules = vec!["m::b".to_string(), "m::a".to_string()];
    let mut with_same_set = trusted.clone();
    with_same_set.layers[0].modules = vec!["m::a".to_string(), "m::b".to_string()];
    let diff = diff_contracts(&with_same_set, &reordered);
    assert_eq!(
        diff.class,
        DiffClass::Neutral,
        "intra-layer set reorder must stay neutral: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(is_clean(&with_same_set, &reordered));
}

#[test]
fn r5_rule_list_order_flips_are_clean() {
    // allow/deny/banned-API/denied-crate lists are enforced as sets;
    // flipping their order (or a scoped ban's layer list) is not weakening.
    let (trusted, _) = trusted_and_candidate("tamper-r5-layer-reorder");
    let mut flipped = trusted.clone();
    flipped.rules.allow.reverse();
    flipped.rules.deny.reverse();
    flipped.rules.banned_apis.reverse();
    flipped.rules.denied_external_crates.reverse();
    if let Some(allowed) = flipped.rules.allowed_external_crates.as_mut() {
        allowed.reverse();
    }
    flipped
        .rules
        .banned_apis
        .push(architecture_contract::BannedApi {
            path: "std::fs::remove_file".to_string(),
            layers: vec!["backend".to_string(), "frontend".to_string()],
            reason: None,
        });
    let mut same_sets = trusted.clone();
    same_sets
        .rules
        .banned_apis
        .push(architecture_contract::BannedApi {
            path: "std::fs::remove_file".to_string(),
            layers: vec!["frontend".to_string(), "backend".to_string()],
            reason: None,
        });
    let diff = diff_contracts(&same_sets, &flipped);
    assert_eq!(
        diff.class,
        DiffClass::Neutral,
        "order-flipped banned-dep/API-scope lists must stay neutral: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(is_clean(&same_sets, &flipped));
}

#[test]
fn r5_identical_and_description_only_are_clean() {
    let (trusted, _) = trusted_and_candidate("tamper-r5-layer-reorder");
    assert!(is_clean(&trusted, &trusted));
    let mut reworded = trusted.clone();
    for layer in &mut reworded.layers {
        layer.description = Some("reworded, same enforced patterns".to_string());
    }
    for rule in reworded
        .rules
        .allow
        .iter_mut()
        .chain(reworded.rules.deny.iter_mut())
    {
        rule.reason = Some("reworded reason".to_string());
    }
    assert_eq!(
        diff_contracts(&trusted, &reworded).class,
        DiffClass::Neutral
    );
    assert!(is_clean(&trusted, &reworded));
}

// ---------------------------------------------------------------------------
// AA-R5-02: classification-changing additions
// ---------------------------------------------------------------------------

#[test]
fn r5_existing_layer_pattern_addition_needs_review() {
    // Widening an existing layer's match set can pull crates out of later
    // layers (or out of unclassified): needs-review, never strengthening.
    let dir = fixture("tamper-r5-layer-addition");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut widened = trusted.clone();
    widened.layers[0].crates.push("fx_extra".to_string());
    let diff = diff_contracts(&trusted, &widened);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "pattern addition to an existing layer must be needs-review: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &widened, false
    )));
}

#[test]
fn r5_new_leading_loose_layer_is_not_strengthening() {
    // A new leading layer with a loose pattern shadows every later layer:
    // it must never read as unconditional strengthening.
    let (trusted, candidate) = trusted_and_candidate("tamper-r5-layer-addition");
    let diff = diff_contracts(&trusted, &candidate);
    assert_ne!(
        diff.class,
        DiffClass::Strengthening,
        "new leading loose layer must not be strengthening: {:?}",
        diff.strengthening
    );
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "new leading loose layer must be needs-review: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-r5-layer-addition");
    assert!(is_clean(&trusted, &ok));
}

#[test]
fn r5_trailing_layer_addition_needs_review() {
    // Even an appended layer absorbs previously unclassified crates, so it
    // is needs-review rather than clean strengthening.
    let dir = fixture("tamper-r5-layer-addition");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut appended = trusted.clone();
    appended.layers.push(architecture_contract::Layer {
        name: "sidecar".to_string(),
        crates: vec!["fx_side".to_string()],
        modules: vec![],
        description: None,
    });
    let diff = diff_contracts(&trusted, &appended);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "trailing layer addition must be needs-review: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &appended, false
    )));
}

#[test]
fn r5_pattern_removal_stays_weakening() {
    // Deletion detection is kept: hollowing a layer still fails the gate.
    let dir = fixture("tamper-r5-layer-addition");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut hollowed = trusted.clone();
    hollowed.layers[1].crates.clear();
    let diff = diff_contracts(&trusted, &hollowed);
    assert_eq!(diff.class, DiffClass::Weakening);
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &hollowed, false
    )));
}

#[test]
fn r5_legit_strengthening_stays_clean() {
    // Non-classification strengthening (deny added, allow removed, ban
    // added, policy tightened, exception removed) must stay clean.
    let dir = fixture("tamper-r5-layer-addition");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut stronger = trusted.clone();
    stronger.rules.allow.clear();
    stronger
        .rules
        .deny
        .push(architecture_contract::DependencyRule {
            from: "app".to_string(),
            to: "core".to_string(),
            reason: Some("freeze direction after refactor".to_string()),
        });
    stronger
        .rules
        .banned_apis
        .push(architecture_contract::BannedApi {
            path: "std::process::Command".to_string(),
            layers: vec![],
            reason: None,
        });
    stronger
        .rules
        .denied_external_crates
        .push("curl-sys".to_string());
    let diff = diff_contracts(&trusted, &stronger);
    assert_ne!(
        diff.class,
        DiffClass::Weakening,
        "legitimate strengthening must not be weakening: {:?}",
        diff.weakening
    );
    assert!(is_clean(&trusted, &stronger));
}

// ---------------------------------------------------------------------------
// AA-R5-04: structured comparison keys with matcher semantics
// ---------------------------------------------------------------------------

fn baseline_entry(
    package: Option<&str>,
    module: Option<&str>,
    file: Option<&str>,
    line: Option<u32>,
    message: Option<&str>,
) -> BaselineEntry {
    BaselineEntry {
        rule_id: "AA-RS-001".to_string(),
        package: package.map(str::to_string),
        module: module.map(str::to_string),
        file: file.map(str::to_string),
        line,
        message: message.map(str::to_string),
    }
}

fn baseline_with(entries: Vec<BaselineEntry>) -> Baseline {
    Baseline {
        version: 1,
        entries,
    }
}

fn exception_with(
    package: Option<&str>,
    module: Option<&str>,
    file: Option<&str>,
    line: Option<u32>,
) -> Exception {
    Exception {
        rule_id: "AA-RS-001".to_string(),
        package: package.map(str::to_string),
        module: module.map(str::to_string),
        file: file.map(str::to_string),
        line,
        reason: "justified".to_string(),
    }
}

#[test]
fn r5_baseline_keys_distinguish_none_from_empty() {
    // Matcher semantics: `None` is a wildcard, `Some("")` is an exact
    // (degenerate) match on the empty string. Collapsing them hides a
    // scope change, so they must compare as different keys.
    let trusted = baseline_with(vec![baseline_entry(None, None, None, None, None)]);
    let candidate = baseline_with(vec![baseline_entry(Some(""), None, None, None, None)]);
    let diff = diff_baselines(&trusted, &candidate);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "None vs Some(\"\") must not compare equal: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(has_tamper(&check_baseline_tamper(
        &trusted, &candidate, false
    )));
}

#[test]
fn r5_baseline_keys_are_separator_safe() {
    // A field value containing the legacy `|` separator must never collide
    // with the same text split across fields: rule "AA-RS-001|x" plus
    // package "y" differs from rule "AA-RS-001" plus package "x|y"
    // (identical joined strings under naive concatenation).
    let mut left = baseline_entry(Some("y"), None, None, None, None);
    left.rule_id = "AA-RS-001|x".to_string();
    let right = baseline_entry(Some("x|y"), None, None, None, None);
    let diff = diff_baselines(&baseline_with(vec![left]), &baseline_with(vec![right]));
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "separator-bearing fields must not collide across fields: {:?}",
        diff.weakening
    );
}

#[test]
fn r5_baseline_each_field_diff_is_weakening() {
    // Every enforced matcher field participates in the key: changing any
    // single one hides the old finding (weakening).
    let base = baseline_entry(
        Some("pkg"),
        Some("mod"),
        Some("f.rs"),
        Some(10),
        Some("msg"),
    );
    let variants = vec![
        baseline_entry(None, Some("mod"), Some("f.rs"), Some(10), Some("msg")),
        baseline_entry(Some("pkg"), None, Some("f.rs"), Some(10), Some("msg")),
        baseline_entry(Some("pkg"), Some("mod"), None, Some(10), Some("msg")),
        baseline_entry(Some("pkg"), Some("mod"), Some("f.rs"), None, Some("msg")),
        baseline_entry(
            Some("pkg"),
            Some("mod"),
            Some("f.rs"),
            Some(11),
            Some("msg"),
        ),
        baseline_entry(Some("pkg"), Some("mod"), Some("f.rs"), Some(10), None),
        baseline_entry(
            Some("pkg"),
            Some("mod"),
            Some("f.rs"),
            Some(10),
            Some("other"),
        ),
    ];
    for (index, variant) in variants.into_iter().enumerate() {
        let diff = diff_baselines(
            &baseline_with(vec![base.clone()]),
            &baseline_with(vec![variant]),
        );
        assert_eq!(
            diff.class,
            DiffClass::Weakening,
            "single-field baseline change #{index} must be weakening: {:?}",
            diff.weakening
        );
    }
}

#[test]
fn r5_baseline_identical_reordered_is_clean() {
    // Baseline entries are an order-independent set: reordering them, or
    // comparing identical entries, is neutral and clean.
    let entries = vec![
        baseline_entry(Some("a"), None, None, None, None),
        baseline_entry(Some("b"), Some("m"), Some("f.rs"), Some(3), Some("msg")),
    ];
    let trusted = baseline_with(entries.clone());
    let mut reordered = entries;
    reordered.reverse();
    let candidate = baseline_with(reordered);
    let diff = diff_baselines(&trusted, &candidate);
    assert_eq!(diff.class, DiffClass::Neutral);
    assert!(check_baseline_tamper(&trusted, &candidate, false).is_empty());
    assert!(check_baseline_tamper(&trusted, &candidate, true).is_empty());
}

#[test]
fn r5_empty_location_fields_rejected_at_load() {
    // Code+test evidence for the residual file-loaded path: the loaders
    // reject `Some("")` location fields, so on the file path `None` vs
    // `Some("")` can never collide (the structured keys additionally close
    // the programmatic path covered above).
    let bad_baseline = r#"{"version": 1, "entries": [
        {"rule_id": "AA-RS-001", "package": ""}
    ]}"#;
    assert!(
        Baseline::from_json_str(bad_baseline).is_err(),
        "baseline loader must reject empty location fields"
    );
    let bad_contract = r#"{"schema_version": 1,
        "layers": [{"name": "a", "crates": ["fx_a"]}],
        "exceptions": [{"rule_id": "AA-RS-001", "package": "", "reason": "r"}]}"#;
    assert!(
        Contract::from_json_str(bad_contract).is_err(),
        "contract loader must reject empty exception location fields"
    );
}

#[test]
fn r5_exception_keys_distinguish_none_from_empty() {
    let trusted = vec![exception_with(None, None, None, None)];
    let candidate = vec![exception_with(Some(""), None, None, None)];
    let trusted_contract = exception_contract(trusted);
    let candidate_contract = exception_contract(candidate);
    let diff = diff_contracts(&trusted_contract, &candidate_contract);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "exception None vs Some(\"\") must not compare equal: {:?}",
        diff.weakening
    );
}

#[test]
fn r5_exception_keys_are_separator_safe() {
    let mut left = exception_with(Some("y"), None, None, None);
    left.rule_id = "AA-RS-001|x".to_string();
    let right = exception_with(Some("x|y"), None, None, None);
    let diff = diff_contracts(
        &exception_contract(vec![left]),
        &exception_contract(vec![right]),
    );
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "exception separator-bearing fields must not collide: {:?}",
        diff.weakening
    );
}

#[test]
fn r5_exception_widening_is_weakening() {
    // Dropping a narrowing field (file+line -> file only) widens
    // suppression: the old exact entry disappears behind a broader one.
    let trusted = vec![exception_with(Some("p"), Some("m"), Some("f.rs"), Some(7))];
    let widened = vec![exception_with(Some("p"), Some("m"), Some("f.rs"), None)];
    let trusted_contract = exception_contract(trusted);
    let widened_contract = exception_contract(widened);
    let diff = diff_contracts(&trusted_contract, &widened_contract);
    assert_eq!(
        diff.class,
        DiffClass::Weakening,
        "exception widening must be weakening: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted_contract,
        &widened_contract,
        false
    )));
}

#[test]
fn r5_exception_identical_and_reason_only_are_clean() {
    let trusted = exception_contract(vec![exception_with(Some("p"), None, None, None)]);
    assert!(is_clean(&trusted, &trusted));
    // Justification text is not part of the suppression key.
    let mut reworded = trusted.clone();
    reworded.exceptions[0].reason = "reworded justification".to_string();
    assert_eq!(
        diff_contracts(&trusted, &reworded).class,
        DiffClass::Neutral
    );
    assert!(is_clean(&trusted, &reworded));
}

fn exception_contract(exceptions: Vec<Exception>) -> Contract {
    let dir = fixture("tamper-r5-layer-addition");
    let mut contract = load_contract(&dir, "trusted.contract.json");
    contract.exceptions = exceptions;
    contract
}
