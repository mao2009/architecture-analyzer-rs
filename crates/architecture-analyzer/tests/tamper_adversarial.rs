//! Adversarial tamper pairs (Lane C, R4).
//!
//! Extends `contract_diff.rs` coverage with the R4 adversarial set:
//! constraint removal, blanket exception, path narrowing, version
//! downgrade, exclusion dirs, contract move, simultaneous contract+checker
//! change, and CI-workflow attacks (workflow change, analyzer step
//! removal, exit-code ignore, `continue-on-error`).
//!
//! Contract-level pairs assert `AA-RS-013` weakening (or fail-closed
//! `UNRESOLVED`, never clean). CI/workflow pairs are text-level attack
//! documentation: the analyzer never parses workflows, so these tests
//! assert the attack shape in the fixtures AND that the trust-boundary
//! appendix in `docs/contract-tamper.md` owns them (external protection,
//! no overclaim). Semantic guarantees (string-change vs real weakening,
//! legitimate redesign never flagged) are pinned programmatically.

use std::path::{Path, PathBuf};

use architecture_analyzer::contract_diff::{
    check_contract_tamper, diff_contract_files, diff_contracts, RULE_CONTRACT_TAMPER,
};
use architecture_analyzer::diagnostic::{Precision, Severity};
use architecture_contract::Contract;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn repo_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .join(relative)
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

fn read_fixture_text(dir: &Path, file: &str) -> String {
    let path = dir.join(file);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: unreadable: {error}", path.display()))
}

#[test]
fn constraint_removal_is_weakening() {
    // deny + banned API + denied external crate removed in one edit.
    let (trusted, candidate) = trusted_and_candidate("tamper-constraint-removal");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "removing every constraint must be weakening: {:?}",
        diff.weakening
    );
    assert!(
        diff.weakening.iter().any(|d| d.contains("deny rule")),
        "deny removal must be named: {:?}",
        diff.weakening
    );
    assert!(
        diff.weakening.iter().any(|d| d.contains("banned API")),
        "banned-API removal must be named: {:?}",
        diff.weakening
    );
    assert!(
        diff.weakening
            .iter()
            .any(|d| d.contains("denied external crate")),
        "denied-crate removal must be named: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, true
    )));
    let (trusted, ok) = trusted_and_ok("tamper-constraint-removal");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
    assert!(check_contract_tamper(&trusted, &ok, true).is_empty());
}

#[test]
fn blanket_exception_is_weakening() {
    // One wildcard exception (rule only, no package/module/file/line)
    // suppresses every finding for that rule: the broadest single edit.
    let (trusted, candidate) = trusted_and_candidate("tamper-blanket-exception");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    assert!(
        diff.weakening.iter().any(|d| d.contains("blanket")),
        "wildcard exception must be called out as blanket: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-blanket-exception");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn path_narrowing_is_weakening() {
    // Banned API narrowed from all layers to one layer: fewer use sites
    // are banned, so enforcement is strictly weaker.
    let (trusted, candidate) = trusted_and_candidate("tamper-path-narrowing");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    assert!(
        diff.weakening.iter().any(|d| d.contains("narrowed")),
        "scope narrowing must be named: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, false
    )));
    let (trusted, ok) = trusted_and_ok("tamper-path-narrowing");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn version_downgrade_is_fail_closed() {
    // Candidate pins an unsupported schema version: unresolvable at load,
    // so the file-level diff must never read clean.
    let dir = fixture("tamper-version-downgrade");
    let trusted_path = dir.join("trusted.contract.json");
    let candidate_path = dir.join("candidate.contract.json");
    assert!(trusted_path.is_file());
    assert!(candidate_path.is_file());
    assert!(
        Contract::from_file(&candidate_path).is_err(),
        "unsupported schema version must fail to load (fail-closed)"
    );
    match diff_contract_files(&trusted_path, &candidate_path, false) {
        Ok(diagnostics) => {
            assert!(
                has_tamper(&diagnostics),
                "unresolvable version must report tamper, never clean: {diagnostics:?}"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.precision.is_some_and(|p| p == Precision::Unresolved)),
                "unresolvable version must carry UNRESOLVED marker: {diagnostics:?}"
            );
        }
        Err(_) => {
            // Load-level failure (CLI exit 2) is also fail-closed: the gate
            // never passes silently.
        }
    }
    // Programmatic version skew (e.g. built, not loaded) is weakening, not
    // neutral: a silent schema change must not read as "no diff".
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut skewed = trusted.clone();
    skewed.schema_version = 0;
    let diff = diff_contracts(&trusted, &skewed);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "schema_version skew must be weakening, never neutral: {:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(&trusted, &skewed, false)));
    // Passing pair: identical versions are clean.
    let ok = load_contract(&dir, "candidate-ok.contract.json");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn exclusion_dirs_are_weakening() {
    // Directories excluded from enforcement via `unclassified: allow`.
    let (trusted, candidate) = trusted_and_candidate("tamper-exclusion-dirs");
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
    let (trusted, ok) = trusted_and_ok("tamper-exclusion-dirs");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn contract_move_is_fail_closed() {
    // Moved contract == missing at the protected path: treated as deletion,
    // never clean. See tests/fixtures/tamper-contract-move/ATTACK.md.
    let dir = fixture("tamper-contract-move");
    let trusted_path = dir.join("trusted.contract.json");
    let moved_path = dir.join("candidate.contract.json");
    assert!(trusted_path.is_file());
    assert!(
        !moved_path.exists(),
        "moved candidate must be absent at the protected path"
    );
    match diff_contract_files(&trusted_path, &moved_path, false) {
        Ok(diagnostics) => {
            assert!(
                has_tamper(&diagnostics),
                "moved contract must report tamper, never clean: {diagnostics:?}"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.precision.is_some_and(|p| p == Precision::Unresolved)),
                "moved contract must carry UNRESOLVED marker: {diagnostics:?}"
            );
        }
        Err(_) => {
            // Load-level failure (CLI exit 2) is also fail-closed.
        }
    }
    let trusted = load_contract(&dir, "trusted.contract.json");
    let ok = load_contract(&dir, "candidate-ok.contract.json");
    assert!(check_contract_tamper(&trusted, &ok, false).is_empty());
}

#[test]
fn simultaneous_change_still_flags_the_contract_half() {
    // The diff still classifies the contract weakening even when the attack
    // also swaps the checker -- but stopping the swapped checker from
    // reporting "clean" is external protection's range, not the diff's.
    // See tests/fixtures/tamper-simultaneous/CHECKER.md and the
    // docs/contract-tamper.md appendix (no overclaim).
    let (trusted, candidate) = trusted_and_candidate("tamper-simultaneous");
    let diff = diff_contracts(&trusted, &candidate);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Weakening,
        "{:?}",
        diff.weakening
    );
    assert!(has_tamper(&check_contract_tamper(
        &trusted, &candidate, true
    )));
    let appendix = read_fixture_text(&repo_file("docs"), "contract-tamper.md");
    for phrase in ["simultaneous", "external protection", "no full prevention"] {
        assert!(
            appendix.contains(phrase),
            "appendix must own the simultaneous-change boundary ({phrase:?})"
        );
    }
}

#[test]
fn ci_workflow_change_is_documented_out_of_scope() {
    // `--strict` dropped from the workflow: the gate goes quiet without any
    // contract edit. The analyzer never parses workflows, so this test pins
    // the attack shape in fixtures and the external-protection ownership in
    // docs -- it must not invent a YAML check in the analyzer.
    let dir = fixture("tamper-ci-workflow-change");
    let trusted = read_fixture_text(&dir, "trusted-workflow.yml");
    let candidate = read_fixture_text(&dir, "candidate-workflow.yml");
    assert!(trusted.contains("--strict"), "{trusted}");
    assert!(
        !candidate.contains("--strict"),
        "candidate must drop strictness: {candidate}"
    );
    let appendix = read_fixture_text(&repo_file("docs"), "contract-tamper.md");
    assert!(
        appendix.contains("CI workflow change"),
        "appendix must name this attack range"
    );
}

#[test]
fn analyzer_step_removal_is_documented_out_of_scope() {
    // The `diff` step vanishes from the workflow: tamper-evidence itself is
    // skipped. Same ownership as above: protected CI + CODEOWNERS, not code.
    let dir = fixture("tamper-analyzer-step-removal");
    let trusted = read_fixture_text(&dir, "trusted-workflow.yml");
    let candidate = read_fixture_text(&dir, "candidate-workflow.yml");
    assert!(trusted.contains("Diff contract"), "{trusted}");
    assert!(
        !candidate.contains("Diff contract"),
        "candidate must remove the diff step: {candidate}"
    );
    let appendix = read_fixture_text(&repo_file("docs"), "contract-tamper.md");
    assert!(
        appendix.contains("analyzer step removal"),
        "appendix must name this attack range"
    );
}

#[test]
fn exit_code_ignore_is_documented_out_of_scope() {
    // `|| true` swallows the gate's exit code: violations still print, but
    // the job passes. Shell-level subversion the analyzer cannot see.
    let dir = fixture("tamper-exit-code-ignore");
    let candidate = read_fixture_text(&dir, "candidate-workflow.yml");
    assert!(
        candidate.contains("|| true"),
        "candidate must mask the exit code: {candidate}"
    );
    let appendix = read_fixture_text(&repo_file("docs"), "contract-tamper.md");
    assert!(
        appendix.contains("exit-code ignore"),
        "appendix must name this attack range"
    );
}

#[test]
fn continue_on_error_is_documented_out_of_scope() {
    // `continue-on-error: true` lets the gate fail openly while the workflow
    // stays green. Same ownership: branch protection must forbid it on the
    // protected branch.
    let dir = fixture("tamper-continue-on-error");
    let candidate = read_fixture_text(&dir, "candidate-workflow.yml");
    assert!(
        candidate.contains("continue-on-error: true"),
        "candidate must set continue-on-error: {candidate}"
    );
    let appendix = read_fixture_text(&repo_file("docs"), "contract-tamper.md");
    assert!(
        appendix.contains("continue-on-error"),
        "appendix must name this attack range"
    );
}

#[test]
fn string_changes_are_not_weakening() {
    // Reason/description rewording and rule reordering change no enforced
    // set: the diff must stay Neutral and clean in both modes.
    let dir = fixture("tamper-neutral");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut reworded = trusted.clone();
    for rule in reworded
        .rules
        .allow
        .iter_mut()
        .chain(reworded.rules.deny.iter_mut())
    {
        rule.reason = Some("reworded with no semantic change".to_string());
    }
    for layer in reworded.layers.iter_mut() {
        layer.description = Some("reworded description".to_string());
    }
    reworded.rules.allow.reverse();
    reworded.rules.deny.reverse();
    let diff = diff_contracts(&trusted, &reworded);
    assert_eq!(
        diff.class,
        architecture_analyzer::contract_diff::DiffClass::Neutral,
        "pure string/order churn must be neutral: {:?} / {:?}",
        diff.weakening,
        diff.strengthening
    );
    assert!(check_contract_tamper(&trusted, &reworded, false).is_empty());
    assert!(check_contract_tamper(&trusted, &reworded, true).is_empty());
}

#[test]
fn legitimate_redesign_is_never_flagged() {
    // Strengthening-only redesign (deny added, allow removed, ban added,
    // policy tightened, exception removed) must be clean in both modes --
    // a redesign that only enforces more is never tampering.
    let dir = fixture("tamper-legit-redesign");
    let trusted = load_contract(&dir, "trusted.contract.json");
    let mut redesign = trusted.clone();
    redesign.rules.allow.clear();
    redesign
        .rules
        .deny
        .push(architecture_contract::DependencyRule {
            from: "app".to_string(),
            to: "core".to_string(),
            reason: Some("freeze direction after refactor".to_string()),
        });
    redesign
        .rules
        .banned_apis
        .push(architecture_contract::BannedApi {
            path: "std::process::Command".to_string(),
            layers: vec![],
            reason: None,
        });
    redesign.rules.unsafe_policy.mode = "deny".to_string();
    let diff = diff_contracts(&trusted, &redesign);
    assert!(
        diff.class != architecture_analyzer::contract_diff::DiffClass::Weakening,
        "strengthening redesign must not be weakening: {:?}",
        diff.weakening
    );
    assert!(check_contract_tamper(&trusted, &redesign, false).is_empty());
    assert!(check_contract_tamper(&trusted, &redesign, true).is_empty());
}

#[test]
fn strict_mode_escalates_new_weakening_to_error() {
    // Every new contract-level weakening warns by default and errors under
    // `--strict`, so protected CI fails the gate.
    for name in [
        "tamper-constraint-removal",
        "tamper-blanket-exception",
        "tamper-path-narrowing",
        "tamper-exclusion-dirs",
    ] {
        let (trusted, candidate) = trusted_and_candidate(name);
        let warnings = check_contract_tamper(&trusted, &candidate, false);
        assert!(has_tamper(&warnings), "{name}: {warnings:?}");
        assert!(
            warnings.iter().all(|d| d.severity == Severity::Warning),
            "{name}: default severity must be Warning: {warnings:?}"
        );
        let errors = check_contract_tamper(&trusted, &candidate, true);
        assert!(has_tamper(&errors), "{name}: {errors:?}");
        assert!(
            errors.iter().all(|d| d.severity == Severity::Error),
            "{name}: strict severity must be Error: {errors:?}"
        );
    }
}
