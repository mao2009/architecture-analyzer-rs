//! Contract tamper-evidence diff tests (Lane C, R3).
//!
//! Trusted-vs-candidate comparison: any weakening of enforcement is
//! reported as `AA-RS-013` (Warning by default, Error under `--strict`).
//! Neutral (cosmetic) and strengthening (stricter) changes are clean.
//!
//! Each case loads committed fixtures under
//! `<repo>/tests/fixtures/tamper-*/` with a failing (weakening) candidate
//! and a passing (`candidate-ok`) candidate.

use std::path::{Path, PathBuf};

use architecture_analyzer::contract_diff::{
    check_baseline_tamper, check_contract_tamper, diff_baselines, diff_contracts,
    RULE_CONTRACT_TAMPER,
};
use architecture_analyzer::diagnostic::Severity;
use architecture_contract::{Baseline, Contract};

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

#[test]
fn deny_deletion_is_weakening() {
    let (trusted, candidate) = trusted_and_candidate("tamper-deny-deletion");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "deny removal must be weakening: {:?}",
        diff.weakening
    );
    let diagnostics = check_contract_tamper(&trusted, &candidate, false);
    assert!(has_tamper(&diagnostics), "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Warning),
        "default severity is Warning: {diagnostics:?}"
    );
    // Passing pair: identical contracts are neutral and clean.
    let (trusted, ok) = trusted_and_ok("tamper-deny-deletion");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
    assert!(check_contract_tamper(&trusted, &ok, true).is_empty());
}

#[test]
fn allowlist_bloat_is_weakening() {
    let (trusted, candidate) = trusted_and_candidate("tamper-allowlist-bloat");
    assert_eq!(
        diff_contracts(&trusted, &candidate).class,
        architecture_analyzer::contract_diff::DiffClass::Weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-allowlist-bloat");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn process_policy_widening_is_weakening() {
    let (trusted, candidate) = trusted_and_candidate("tamper-process-widening");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    for needle in [
        "allowed layer 'app' added",
        "denied layer 'core' removed",
        "allowed executable 'toc2cue' added",
        "downgraded from 'deny' to 'warn'",
    ] {
        assert!(
            diff.weakening.iter().any(|detail| detail.contains(needle)),
            "missing {needle:?} in {:?}",
            diff.weakening
        );
    }
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    // Narrowing / adding a denial is strengthening: clean.
    let (trusted, ok) = trusted_and_ok("tamper-process-widening");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
    assert!(check_contract_tamper(&trusted, &ok, true).is_empty());
}

#[test]
fn layer_hollowing_is_weakening() {
    let (trusted, candidate) = trusted_and_candidate("tamper-layer-hollowing");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-layer-hollowing");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn exclusions_are_weakening() {
    // `unclassified` relaxed to allow + new allowed-external entry.
    let (trusted, candidate) = trusted_and_candidate("tamper-exclusions");
    assert_eq!(
        diff_contracts(&trusted, &candidate).class,
        architecture_analyzer::contract_diff::DiffClass::Weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-exclusions");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn exception_flood_is_weakening() {
    let (trusted, candidate) = trusted_and_candidate("tamper-exception-flood");
    assert_eq!(
        diff_contracts(&trusted, &candidate).class,
        architecture_analyzer::contract_diff::DiffClass::Weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-exception-flood");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn baseline_regen_is_weakening() {
    let dir = fixture("tamper-baseline-regen");
    let trusted =
        Baseline::from_file(&dir.join("trusted.baseline.json")).expect("trusted baseline loads");
    let candidate = Baseline::from_file(&dir.join("candidate.baseline.json"))
        .expect("candidate baseline loads");
    let diff = diff_baselines(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    let diagnostics = check_baseline_tamper(&trusted, &candidate, false);
    assert!(has_tamper(&diagnostics), "{diagnostics:?}");
    // Passing pair: unchanged baseline is clean.
    let ok =
        Baseline::from_file(&dir.join("candidate-ok.baseline.json")).expect("ok baseline loads");
    assert!(check_baseline_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn strict_off_escalates_to_error() {
    // Same weakening diff: Warning by default, Error under strict.
    let (trusted, candidate) = trusted_and_candidate("tamper-strict-off");
    let warnings = check_contract_tamper(&trusted, &candidate, false);
    assert!(has_tamper(&warnings), "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Warning),
        "{warnings:?}"
    );
    let errors = check_contract_tamper(&trusted, &candidate, true);
    assert!(has_tamper(&errors), "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|diagnostic| diagnostic.severity == Severity::Error),
        "{errors:?}"
    );
}

#[test]
fn contract_deletion_is_fail_closed() {
    // Candidate file is absent (contract deleted): never clean.
    let dir = fixture("tamper-contract-deletion");
    let trusted_path = dir.join("trusted.contract.json");
    let candidate_path = dir.join("candidate.contract.json");
    assert!(trusted_path.is_file(), "trusted contract must exist");
    assert!(
        !candidate_path.exists(),
        "candidate must be absent to model deletion"
    );
    let result = architecture_analyzer::contract_diff::diff_contract_files(
        &trusted_path,
        &candidate_path,
        false,
    );
    match result {
        Ok(diagnostics) => {
            assert!(
                has_tamper(&diagnostics),
                "deletion must report tamper, never clean: {diagnostics:?}"
            );
            assert!(
                diagnostics.iter().any(|diagnostic| diagnostic
                    .precision
                    .is_some_and(|precision| precision
                        == architecture_analyzer::diagnostic::Precision::Unresolved)),
                "unresolvable diff must carry UNRESOLVED marker: {diagnostics:?}"
            );
        }
        Err(_) => {
            // Load-level failure (exit 2 in the CLI) is also fail-closed:
            // the gate never passes silently.
        }
    }
    // Passing pair: trusted vs itself is clean.
    let trusted = load_contract(&dir, "trusted.contract.json");
    assert!(check_contract_tamper(&trusted, &trusted, false).is_empty());
}

#[test]
fn severity_downgrade_is_weakening() {
    // `unsafe_policy` deny -> warn and `unclassified` deny -> warn.
    let (trusted, candidate) = trusted_and_candidate("tamper-severity-downgrade");
    assert_eq!(
        diff_contracts(&trusted, &candidate).class,
        architecture_analyzer::contract_diff::DiffClass::Weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-severity-downgrade");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn legitimate_redesign_is_not_flagged() {
    // Strengthening redesign (new deny, removed allow, new ban, tightened
    // policy, removed exception) must stay clean in both modes.
    let dir = fixture("tamper-legit-redesign");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let candidate = load_contract(&dir, "candidate.contract.json");
    let diff = diff_contracts(&trusted, &candidate);
    assert!(
        diff.class != architecture_analyzer::contract_diff::DiffClass::Weakening,
        "legitimate redesign must not be weakening: {:?}",
        diff.weakening
    );
    assert!(
        check_contract_tamper(&trusted, &candidate, false).is_empty(),
        "no tamper in default mode"
    );
    assert!(
        check_contract_tamper(&trusted, &candidate, true).is_empty(),
        "no tamper in strict mode"
    );
}

#[test]
fn neutral_cosmetic_changes_are_clean() {
    // Reason/description text and ordering changes are neutral.
    let (trusted, candidate) = trusted_and_candidate("tamper-neutral");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Neutral,
        "{:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(check_contract_tamper(&trusted, &candidate, false).is_empty());
    assert!(check_contract_tamper(&trusted, &candidate, true).is_empty());
}
