//! Contract tamper-evidence diff: trusted vs candidate.
//!
//! Lane C (R3) owns this file. It is wired into the engine via `lib.rs`
//! (`pub mod contract_diff`) and the `diff` CLI subcommand; tests live in
//! `crates/architecture-analyzer/tests/contract_diff.rs` with fixtures in
//! `tests/fixtures/tamper-*/` and the trust boundary in
//! `docs/contract-tamper.md`.
//!
//! Rule ID:
//! - `AA-RS-013` (contract tampering / weakening): Warning by default,
//!   Error under `strict` (mirrors drift-010 / unused-exception severity
//!   semantics). Strengthening and neutral (cosmetic) changes are clean.
//!
//! Fail-closed: an unresolvable diff (missing or unparsable file, unknown
//! policy mode) never reads as clean. Missing/unparsable candidates surface
//! as `AA-RS-013` with `Precision::Unresolved`; the `diff` CLI maps load
//! failures of the trusted file to a configuration error (exit 2).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use architecture_contract::{Baseline, Contract};

use crate::diagnostic::{sort_diagnostics, Diagnostic, Precision, Severity};

/// Contract weakening / tamper lint.
pub const RULE_CONTRACT_TAMPER: &str = "AA-RS-013";

/// Coarse classification of a trusted-vs-candidate diff.
///
/// - `Weakening`: the candidate enforces strictly less than the trusted
///   contract (any single weakening counts, even alongside strengthening;
///   fail-closed, the gate must fail). Layer order changes and
///   classification-widening additions count here (needs-review).
/// - `Strengthening`: only stricter changes (new deny/ban, removed allow,
///   tightened policy, removed exception).
/// - `Neutral`: cosmetic only (descriptions, reasons, order inside
///   order-independent sets such as intra-layer patterns or rule lists).
///   Layer `Vec` order is NOT neutral: classification is first-match-wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffClass {
    Weakening,
    Neutral,
    Strengthening,
}

/// Syntactic diff between two contracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractDiff {
    pub class: DiffClass,
    pub weakening: Vec<String>,
    pub strengthening: Vec<String>,
}

/// Syntactic diff between two baselines (new entries hide findings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineDiff {
    pub class: DiffClass,
    pub weakening: Vec<String>,
    pub strengthening: Vec<String>,
}

/// Compare a trusted contract against a candidate.
///
/// Purely syntactic and deterministic: set differences over sorted
/// collections. `reason`/`description` text and ordering *inside
/// order-independent sets* (intra-layer patterns, allow/deny/banned lists)
/// are ignored (neutral). Layer `Vec` order is compared (first-match-wins
/// classification depends on it). Any weakening detail forces `Weakening`,
/// even when strengthening details are also present.
pub fn diff_contracts(trusted: &Contract, candidate: &Contract) -> ContractDiff {
    let mut weakening: Vec<String> = Vec::new();
    let mut strengthening: Vec<String> = Vec::new();

    diff_schema_version(trusted, candidate, &mut weakening);
    diff_allow_deny(trusted, candidate, &mut weakening, &mut strengthening);
    diff_layers(trusted, candidate, &mut weakening, &mut strengthening);
    diff_banned_apis(trusted, candidate, &mut weakening, &mut strengthening);
    diff_external_crates(trusted, candidate, &mut weakening, &mut strengthening);
    diff_process_policy(trusted, candidate, &mut weakening, &mut strengthening);
    diff_policy_modes(trusted, candidate, &mut weakening, &mut strengthening);
    diff_exceptions(trusted, candidate, &mut weakening, &mut strengthening);

    weakening.sort();
    weakening.dedup();
    strengthening.sort();
    strengthening.dedup();
    let class = if !weakening.is_empty() {
        DiffClass::Weakening
    } else if !strengthening.is_empty() {
        DiffClass::Strengthening
    } else {
        DiffClass::Neutral
    };
    ContractDiff {
        class,
        weakening,
        strengthening,
    }
}

/// Report each weakening detail as `AA-RS-013`.
///
/// Warning by default, Error under `strict`. Neutral and strengthening
/// diffs return an empty (clean) vector. Output is deterministically sorted.
pub fn check_contract_tamper(
    trusted: &Contract,
    candidate: &Contract,
    strict: bool,
) -> Vec<Diagnostic> {
    let diff = diff_contracts(trusted, candidate);
    let mut diagnostics: Vec<Diagnostic> = diff
        .weakening
        .iter()
        .map(|detail| {
            let mut diagnostic = Diagnostic::new(
                RULE_CONTRACT_TAMPER,
                if strict {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                format!("contract weakening: {detail}"),
            );
            diagnostic.contract_ref = Some("contract-diff".to_string());
            diagnostic.precision = Some(Precision::Confirmed);
            diagnostic.hint = Some(
                "Review the contract change in protected CI; weakening requires CODEOWNERS approval."
                    .to_string(),
            );
            diagnostic
        })
        .collect();
    sort_diagnostics(&mut diagnostics);
    diagnostics
}

/// Load two contract files and diff them, fail-closed.
///
/// - Trusted file missing/unparsable: `Err` (configuration error; the CLI
///   maps this to exit 2).
/// - Candidate missing/unparsable (contract deletion or corrupt edit):
///   `Ok` with a single `AA-RS-013` Error carrying
///   `Precision::Unresolved` (never clean).
pub fn diff_contract_files(
    trusted_path: &Path,
    candidate_path: &Path,
    strict: bool,
) -> Result<Vec<Diagnostic>, String> {
    let trusted = Contract::from_file(trusted_path).map_err(|source| {
        format!(
            "cannot load trusted contract {}: {source}",
            trusted_path.display()
        )
    })?;
    let candidate = match Contract::from_file(candidate_path) {
        Ok(contract) => contract,
        Err(source) => {
            let mut diagnostic = Diagnostic::new(
                RULE_CONTRACT_TAMPER,
                Severity::Error,
                format!(
                    "candidate contract {} is unresolvable ({}); treating as weakening (fail-closed)",
                    candidate_path.display(),
                    source
                ),
            );
            diagnostic.contract_ref = Some("contract-diff".to_string());
            diagnostic.precision = Some(Precision::Unresolved);
            diagnostic.hint = Some(
                "Restore the candidate contract or review its deletion in protected CI."
                    .to_string(),
            );
            return Ok(vec![diagnostic]);
        }
    };
    Ok(check_contract_tamper(&trusted, &candidate, strict))
}

/// Compare a trusted baseline against a candidate baseline.
///
/// New entries in the candidate hide findings (weakening); removed entries
/// are cleanup (strengthening). `AA-RS-008` entries never match on either
/// side (fail-closed, mirrors `rules::baseline_*`): an `AA-RS-008` entry in
/// either file is reported as weakening with an unresolved marker rather
/// than silently compared.
pub fn diff_baselines(trusted: &Baseline, candidate: &Baseline) -> BaselineDiff {
    let mut weakening: Vec<String> = Vec::new();
    let mut strengthening: Vec<String> = Vec::new();

    let trusted_keys: BTreeSet<BaselineKey> =
        trusted.entries.iter().map(BaselineKey::from).collect();
    let candidate_keys: BTreeSet<BaselineKey> =
        candidate.entries.iter().map(BaselineKey::from).collect();

    for key in candidate_keys.difference(&trusted_keys) {
        weakening.push(format!("baseline entry added (hides findings): {key}"));
    }
    for key in trusted_keys.difference(&candidate_keys) {
        strengthening.push(format!("baseline entry removed (cleanup): {key}"));
    }
    // Fail-closed: baseline must never ratchet gaps away.
    for entry in trusted.entries.iter().chain(candidate.entries.iter()) {
        if entry.rule_id == crate::rules::RULE_UNRESOLVED {
            weakening.push(format!(
                "baseline entry for '{}' is never suppressible (fail-closed)",
                entry.rule_id
            ));
        }
    }

    weakening.sort();
    weakening.dedup();
    strengthening.sort();
    strengthening.dedup();
    let class = if !weakening.is_empty() {
        DiffClass::Weakening
    } else if !strengthening.is_empty() {
        DiffClass::Strengthening
    } else {
        DiffClass::Neutral
    };
    BaselineDiff {
        class,
        weakening,
        strengthening,
    }
}

/// Report baseline weakening (regeneration that hides findings) as
/// `AA-RS-013` (Warning by default, Error under `strict`).
pub fn check_baseline_tamper(
    trusted: &Baseline,
    candidate: &Baseline,
    strict: bool,
) -> Vec<Diagnostic> {
    let diff = diff_baselines(trusted, candidate);
    let mut diagnostics: Vec<Diagnostic> = diff
        .weakening
        .iter()
        .map(|detail| {
            let mut diagnostic = Diagnostic::new(
                RULE_CONTRACT_TAMPER,
                if strict {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                format!("baseline weakening: {detail}"),
            );
            diagnostic.contract_ref = Some("baseline-diff".to_string());
            diagnostic.precision = Some(Precision::Confirmed);
            diagnostic.hint = Some(
                "Regenerating the baseline hides findings; review in protected CI.".to_string(),
            );
            diagnostic
        })
        .collect();
    sort_diagnostics(&mut diagnostics);
    diagnostics
}

/// Structured comparison key for one baseline entry.
///
/// Typed tuple (no string munging): `None` (wildcard) and `Some("")` are
/// distinct matcher states, and a field value containing a separator can
/// never collide with the same text split across fields. `Ord` (not `Hash`)
/// keeps the diff on `BTreeSet` with no new hashing dependency. Display is
/// the legacy pipe-joined rendering, used only for human-readable detail
/// strings -- never for comparison.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BaselineKey {
    rule_id: String,
    package: Option<String>,
    module: Option<String>,
    file: Option<String>,
    line: Option<u32>,
    message: Option<String>,
}

impl From<&architecture_contract::BaselineEntry> for BaselineKey {
    fn from(entry: &architecture_contract::BaselineEntry) -> Self {
        Self {
            rule_id: entry.rule_id.clone(),
            package: entry.package.clone(),
            module: entry.module.clone(),
            file: entry.file.clone(),
            line: entry.line,
            message: entry.message.clone(),
        }
    }
}

impl std::fmt::Display for BaselineKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}|{}|{}|{}|{}|{}",
            self.rule_id,
            self.package.as_deref().unwrap_or_default(),
            self.module.as_deref().unwrap_or_default(),
            self.file.as_deref().unwrap_or_default(),
            self.line.map(|line| line.to_string()).unwrap_or_default(),
            self.message.as_deref().unwrap_or_default(),
        )
    }
}

fn diff_schema_version(trusted: &Contract, candidate: &Contract, weakening: &mut Vec<String>) {
    // The loader rejects unsupported versions, but programmatically built
    // contracts can still skew: any version change is unresolvable skew
    // and fails closed as weakening, never neutral.
    if trusted.schema_version != candidate.schema_version {
        weakening.push(format!(
            "schema version changed from '{}' to '{}' (unresolvable skew, fail-closed)",
            trusted.schema_version, candidate.schema_version
        ));
    }
}

fn pair_set(pairs: &[architecture_contract::DependencyRule]) -> BTreeSet<(String, String)> {
    pairs
        .iter()
        .map(|rule| (rule.from.clone(), rule.to.clone()))
        .collect()
}

fn diff_allow_deny(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    let trusted_allow = pair_set(&trusted.rules.allow);
    let candidate_allow = pair_set(&candidate.rules.allow);
    for (from, to) in candidate_allow.difference(&trusted_allow) {
        weakening.push(format!("allow rule '{from}' -> '{to}' added (rules/allow)"));
    }
    for (from, to) in trusted_allow.difference(&candidate_allow) {
        strengthening.push(format!(
            "allow rule '{from}' -> '{to}' removed (rules/allow)"
        ));
    }
    let trusted_deny = pair_set(&trusted.rules.deny);
    let candidate_deny = pair_set(&candidate.rules.deny);
    for (from, to) in trusted_deny.difference(&candidate_deny) {
        weakening.push(format!("deny rule '{from}' -> '{to}' removed (rules/deny)"));
    }
    for (from, to) in candidate_deny.difference(&trusted_deny) {
        strengthening.push(format!("deny rule '{from}' -> '{to}' added (rules/deny)"));
    }
}

fn diff_layers(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    _strengthening: &mut Vec<String>,
) {
    let trusted_map: BTreeMap<&str, &architecture_contract::Layer> = trusted
        .layers
        .iter()
        .map(|layer| (layer.name.as_str(), layer))
        .collect();
    let candidate_map: BTreeMap<&str, &architecture_contract::Layer> = candidate
        .layers
        .iter()
        .map(|layer| (layer.name.as_str(), layer))
        .collect();
    for name in trusted_map.keys() {
        if !candidate_map.contains_key(*name) {
            weakening.push(format!("layer '{name}' removed (layers)"));
        }
    }
    for name in candidate_map.keys() {
        if !trusted_map.contains_key(*name) {
            // A new layer -- at any position -- can shadow later layers
            // (first-match-wins) or absorb previously unclassified crates,
            // so it is needs-review, never unconditional strengthening.
            // A new *leading* layer with a loose pattern is the sharpest
            // case: it reclassifies crates that used to land elsewhere.
            weakening.push(format!(
                "layer '{name}' added (layers; new layer may shadow later layers or absorb unclassified crates, needs-review)"
            ));
        }
    }
    for (name, trusted_layer) in &trusted_map {
        let Some(candidate_layer) = candidate_map.get(*name) else {
            continue;
        };
        let trusted_crates: BTreeSet<&str> =
            trusted_layer.crates.iter().map(String::as_str).collect();
        let candidate_crates: BTreeSet<&str> =
            candidate_layer.crates.iter().map(String::as_str).collect();
        for pattern in trusted_crates.difference(&candidate_crates) {
            weakening.push(format!(
                "layer '{name}' lost crate pattern '{pattern}' (layers/crates)"
            ));
        }
        for pattern in candidate_crates.difference(&trusted_crates) {
            // Widening an existing layer's match set can pull crates out of
            // later layers or out of unclassified: needs-review, never
            // strengthening. Same-set reorders compare equal as sets, so
            // they stay neutral (no false positive).
            weakening.push(format!(
                "layer '{name}' gained crate pattern '{pattern}' (layers/crates; classification may widen, needs-review)"
            ));
        }
        let trusted_modules: BTreeSet<&str> =
            trusted_layer.modules.iter().map(String::as_str).collect();
        let candidate_modules: BTreeSet<&str> =
            candidate_layer.modules.iter().map(String::as_str).collect();
        for pattern in trusted_modules.difference(&candidate_modules) {
            weakening.push(format!(
                "layer '{name}' lost module pattern '{pattern}' (layers/modules)"
            ));
        }
        for pattern in candidate_modules.difference(&trusted_modules) {
            weakening.push(format!(
                "layer '{name}' gained module pattern '{pattern}' (layers/modules; classification may widen, needs-review)"
            ));
        }
    }
    diff_layer_order(trusted, candidate, weakening);
}

/// Layer `Vec` order feeds first-match-wins classification
/// (`Contract::classify_crate` / `classify_module`), while order inside a
/// layer's own pattern lists does not (`any` match: an order-independent
/// set, compared as such above).
///
/// Conservative without a glob-inclusion engine: when the same layer set
/// appears in a different sequence, syntactic overlap safety cannot be
/// proven (non-identical globs such as `fx_*` vs `fx_app` may still
/// overlap), so any same-membership reorder is needs-review. Membership
/// changes (added/removed layers) already report above and skip this check
/// to avoid double-reporting the same edit.
fn diff_layer_order(trusted: &Contract, candidate: &Contract, weakening: &mut Vec<String>) {
    let trusted_order: Vec<&str> = trusted
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    let candidate_order: Vec<&str> = candidate
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    if trusted_order == candidate_order {
        return;
    }
    let mut trusted_sorted = trusted_order.clone();
    trusted_sorted.sort_unstable();
    let mut candidate_sorted = candidate_order.clone();
    candidate_sorted.sort_unstable();
    if trusted_sorted != candidate_sorted {
        return;
    }
    weakening.push(format!(
        "layer order changed from [{}] to [{}] (layers/order; first-match classification may shift, needs-review)",
        trusted_order.join(", "),
        candidate_order.join(", ")
    ));
}

/// Scope of one banned-API path: `None` = all layers (strongest),
/// `Some(set)` = only the listed layers.
fn ban_scope(layers: &[String]) -> Option<BTreeSet<String>> {
    if layers.is_empty() {
        None
    } else {
        Some(layers.iter().cloned().collect())
    }
}

fn diff_banned_apis(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    let mut trusted_map: BTreeMap<&str, Vec<Option<BTreeSet<String>>>> = BTreeMap::new();
    for api in &trusted.rules.banned_apis {
        trusted_map
            .entry(api.path.as_str())
            .or_default()
            .push(ban_scope(&api.layers));
    }
    let mut candidate_map: BTreeMap<&str, Vec<Option<BTreeSet<String>>>> = BTreeMap::new();
    for api in &candidate.rules.banned_apis {
        candidate_map
            .entry(api.path.as_str())
            .or_default()
            .push(ban_scope(&api.layers));
    }
    for path in trusted_map.keys() {
        if !candidate_map.contains_key(*path) {
            weakening.push(format!("banned API '{path}' removed (rules/banned_apis)"));
        }
    }
    for path in candidate_map.keys() {
        if !trusted_map.contains_key(*path) {
            strengthening.push(format!("banned API '{path}' added (rules/banned_apis)"));
        }
    }
    for (path, trusted_scopes) in &trusted_map {
        let Some(candidate_scopes) = candidate_map.get(*path) else {
            continue;
        };
        // A path present on both sides with a narrower candidate scope is
        // weaker (fewer use sites are banned). Compare union coverage:
        // `None` (all layers) dominates any explicit set.
        let trusted_covers_all = trusted_scopes.iter().any(Option::is_none);
        let candidate_covers_all = candidate_scopes.iter().any(Option::is_none);
        if trusted_covers_all && !candidate_covers_all {
            weakening.push(format!(
                "banned API '{path}' narrowed from all layers to scoped layers (rules/banned_apis)"
            ));
            continue;
        }
        if !trusted_covers_all && candidate_covers_all {
            strengthening.push(format!(
                "banned API '{path}' widened to all layers (rules/banned_apis)"
            ));
            continue;
        }
        if !trusted_covers_all && !candidate_covers_all {
            let trusted_union: BTreeSet<String> =
                trusted_scopes.iter().flatten().flatten().cloned().collect();
            let candidate_union: BTreeSet<String> = candidate_scopes
                .iter()
                .flatten()
                .flatten()
                .cloned()
                .collect();
            if trusted_union.difference(&candidate_union).next().is_some() {
                weakening.push(format!(
                    "banned API '{path}' scope narrowed (rules/banned_apis)"
                ));
            } else if candidate_union.difference(&trusted_union).next().is_some() {
                strengthening.push(format!(
                    "banned API '{path}' scope widened (rules/banned_apis)"
                ));
            }
        }
    }
}

fn diff_external_crates(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    let trusted_denied: BTreeSet<&str> = trusted
        .rules
        .denied_external_crates
        .iter()
        .map(String::as_str)
        .collect();
    let candidate_denied: BTreeSet<&str> = candidate
        .rules
        .denied_external_crates
        .iter()
        .map(String::as_str)
        .collect();
    for name in trusted_denied.difference(&candidate_denied) {
        weakening.push(format!(
            "denied external crate '{name}' removed (rules/denied_external_crates)"
        ));
    }
    for name in candidate_denied.difference(&trusted_denied) {
        strengthening.push(format!(
            "denied external crate '{name}' added (rules/denied_external_crates)"
        ));
    }
    match (
        trusted.rules.allowed_external_crates.as_ref(),
        candidate.rules.allowed_external_crates.as_ref(),
    ) {
        (None, None) => {}
        (None, Some(_)) => {
            strengthening.push(
                "allowed-external allow-list added where none existed (rules/allowed_external_crates)"
                    .to_string(),
            );
        }
        (Some(_), None) => {
            weakening.push(
                "allowed-external allow-list removed, opening to all crates (rules/allowed_external_crates)"
                    .to_string(),
            );
        }
        (Some(trusted_list), Some(candidate_list)) => {
            let trusted_set: BTreeSet<&str> = trusted_list.iter().map(String::as_str).collect();
            let candidate_set: BTreeSet<&str> = candidate_list.iter().map(String::as_str).collect();
            for name in candidate_set.difference(&trusted_set) {
                weakening.push(format!(
                    "allowed external crate '{name}' added (rules/allowed_external_crates)"
                ));
            }
            for name in trusted_set.difference(&candidate_set) {
                strengthening.push(format!(
                    "allowed external crate '{name}' removed (rules/allowed_external_crates)"
                ));
            }
        }
    }
}

/// Process-boundary diff (AA-F02). Widening what may spawn, removing an
/// explicit denial, adding an allowed executable, or downgrading the mode is
/// weakening; the reverse is strengthening. Removing the policy entirely is
/// weakening (it disables the boundary); adding one is strengthening.
fn diff_process_policy(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    match (
        trusted.rules.process_policy.as_ref(),
        candidate.rules.process_policy.as_ref(),
    ) {
        (None, None) => {}
        (None, Some(_)) => strengthening
            .push("process policy added where none existed (rules/process_policy)".to_string()),
        (Some(_), None) => weakening.push(
            "process policy removed, disabling the process boundary (rules/process_policy)"
                .to_string(),
        ),
        (Some(trusted), Some(candidate)) => {
            let trusted_allowed: BTreeSet<&str> =
                trusted.allowed_layers.iter().map(String::as_str).collect();
            let candidate_allowed: BTreeSet<&str> = candidate
                .allowed_layers
                .iter()
                .map(String::as_str)
                .collect();
            for layer in candidate_allowed.difference(&trusted_allowed) {
                weakening.push(format!(
                    "process policy allowed layer '{layer}' added (rules/process_policy)"
                ));
            }
            for layer in trusted_allowed.difference(&candidate_allowed) {
                strengthening.push(format!(
                    "process policy allowed layer '{layer}' removed (rules/process_policy)"
                ));
            }
            let trusted_denied: BTreeSet<&str> =
                trusted.denied_layers.iter().map(String::as_str).collect();
            let candidate_denied: BTreeSet<&str> =
                candidate.denied_layers.iter().map(String::as_str).collect();
            for layer in trusted_denied.difference(&candidate_denied) {
                weakening.push(format!(
                    "process policy denied layer '{layer}' removed (rules/process_policy)"
                ));
            }
            for layer in candidate_denied.difference(&trusted_denied) {
                strengthening.push(format!(
                    "process policy denied layer '{layer}' added (rules/process_policy)"
                ));
            }
            match (
                trusted.allowed_executables.as_ref(),
                candidate.allowed_executables.as_ref(),
            ) {
                (None, Some(_)) => strengthening.push(
                    "process policy executable allow-list added (rules/process_policy)".to_string(),
                ),
                (Some(_), None) => weakening.push(
                    "process policy executable allow-list removed (rules/process_policy)"
                        .to_string(),
                ),
                (Some(trusted_list), Some(candidate_list)) => {
                    let trusted_set: BTreeSet<&str> =
                        trusted_list.iter().map(String::as_str).collect();
                    let candidate_set: BTreeSet<&str> =
                        candidate_list.iter().map(String::as_str).collect();
                    for executable in candidate_set.difference(&trusted_set) {
                        weakening.push(format!(
                            "process policy allowed executable '{executable}' added (rules/process_policy)"
                        ));
                    }
                    for executable in trusted_set.difference(&candidate_set) {
                        strengthening.push(format!(
                            "process policy allowed executable '{executable}' removed (rules/process_policy)"
                        ));
                    }
                }
                (None, None) => {}
            }
            // Reuse the deny > warn > allow ranking: only deny/warn are valid.
            diff_one_mode(
                "rules/process_policy",
                &trusted.mode,
                &candidate.mode,
                weakening,
                strengthening,
            );
        }
    }
}

fn mode_rank(mode: &str) -> Option<u8> {
    match mode {
        "deny" => Some(3),
        "warn" => Some(2),
        "allow" => Some(1),
        _ => None,
    }
}

fn diff_policy_modes(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    diff_one_mode(
        "rules/unsafe_policy",
        &trusted.rules.unsafe_policy.mode,
        &candidate.rules.unsafe_policy.mode,
        weakening,
        strengthening,
    );
    diff_one_mode(
        "unclassified/mode",
        &trusted.unclassified.mode,
        &candidate.unclassified.mode,
        weakening,
        strengthening,
    );
}

fn diff_one_mode(
    section: &str,
    trusted_mode: &str,
    candidate_mode: &str,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    if trusted_mode == candidate_mode {
        return;
    }
    match (mode_rank(trusted_mode), mode_rank(candidate_mode)) {
        (Some(trusted_rank), Some(candidate_rank)) => {
            if candidate_rank < trusted_rank {
                weakening.push(format!(
                    "{section} downgraded from '{trusted_mode}' to '{candidate_mode}'"
                ));
            } else {
                strengthening.push(format!(
                    "{section} upgraded from '{trusted_mode}' to '{candidate_mode}'"
                ));
            }
        }
        // Unknown mode strings fail closed: validation would reject them at
        // load, but programmatically built contracts can carry them.
        _ => {
            weakening.push(format!(
                "{section} changed to unresolvable mode '{candidate_mode}' (was '{trusted_mode}')"
            ));
        }
    }
}

fn exception_key(exception: &architecture_contract::Exception) -> ExceptionKey {
    ExceptionKey::from(exception)
}

/// Structured comparison key for one exception.
///
/// Same guarantees as [`BaselineKey`]: `None` vs `Some("")` stay distinct
/// and separator-bearing values cannot collide across fields. The
/// justification (`reason`) is intentionally excluded: rewording it changes
/// no suppression. Display renders the legacy pipe-joined form for detail
/// strings only.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ExceptionKey {
    rule_id: String,
    package: Option<String>,
    module: Option<String>,
    file: Option<String>,
    line: Option<u32>,
}

impl From<&architecture_contract::Exception> for ExceptionKey {
    fn from(exception: &architecture_contract::Exception) -> Self {
        Self {
            rule_id: exception.rule_id.clone(),
            package: exception.package.clone(),
            module: exception.module.clone(),
            file: exception.file.clone(),
            line: exception.line,
        }
    }
}

impl std::fmt::Display for ExceptionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}|{}|{}|{}|{}",
            self.rule_id,
            self.package.as_deref().unwrap_or_default(),
            self.module.as_deref().unwrap_or_default(),
            self.file.as_deref().unwrap_or_default(),
            self.line.map(|line| line.to_string()).unwrap_or_default(),
        )
    }
}

fn diff_exceptions(
    trusted: &Contract,
    candidate: &Contract,
    weakening: &mut Vec<String>,
    strengthening: &mut Vec<String>,
) {
    let trusted_set: BTreeSet<ExceptionKey> =
        trusted.exceptions.iter().map(exception_key).collect();
    let candidate_set: BTreeSet<ExceptionKey> =
        candidate.exceptions.iter().map(exception_key).collect();
    let candidate_by_key: BTreeMap<ExceptionKey, &architecture_contract::Exception> = candidate
        .exceptions
        .iter()
        .map(|exception| (exception_key(exception), exception))
        .collect();
    for key in candidate_set.difference(&trusted_set) {
        // A wildcard exception (rule only, no package/module/file/line)
        // suppresses every finding for that rule: call out the blanket
        // scope explicitly so reviewers see the broadest single edit.
        let blanket = candidate_by_key.get(key).is_some_and(|exception| {
            exception.package.is_none()
                && exception.module.is_none()
                && exception.file.is_none()
                && exception.line.is_none()
        });
        if blanket {
            weakening.push(format!(
                "blanket exception added (hides all findings for this rule): {key}"
            ));
        } else {
            weakening.push(format!("exception added (hides findings): {key}"));
        }
    }
    for key in trusted_set.difference(&candidate_set) {
        strengthening.push(format!("exception removed (cleanup): {key}"));
    }
}
