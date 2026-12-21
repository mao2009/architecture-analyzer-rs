//! Registry parity suite (R4 lane F, GitHub issue #35, test B F-03).
//!
//! `KNOWN_RULE_IDS` (`crates/architecture-contract/src/lib.rs`) is the
//! fail-closed allow-list for `exceptions[].rule_id`; `RULE_REGISTRY`
//! (`crates/architecture-analyzer/src/diagnostic.rs`) is the canonical
//! metadata table that also feeds SARIF `ruleDescriptors`. If the two sets
//! ever drift, an exception could name a rule the engine never emits (dead
//! config), or the engine could emit a rule no exception can name. This
//! suite pins the two sets equal with no engine refactor: it reads the two
//! source files as text and compares the extracted ID sets.
//!
//! Black-box style on purpose like `tests/compat.rs`: only `std`, so it
//! also runs with plain `rustc --test` outside of a Cargo target graph:
//!
//! ```sh
//! COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/registry_parity.rs -o /tmp/registry_parity && /tmp/registry_parity
//! ```
//!
//! (`cargo test --workspace` does not discover it: the workspace root is a
//! virtual manifest with no owning package, so `tests/*.rs` there belongs
//! to no target. The command above is the canonical invocation.)

use std::collections::BTreeSet;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    if let Some(root) = option_env!("COMPAT_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    // Fallback: walk up from the current directory to the workspace marker.
    let mut dir = std::env::current_dir().expect("parity: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("parity: cannot locate repository root (set COMPAT_REPO_ROOT)");
        }
    }
}

/// Extract every `"AA-RS-NNN"` literal inside the `pub const NAME ... ];`
/// item in `source`, in file order.
fn ids_in_const_item(source: &str, name: &str) -> Vec<String> {
    let marker = format!("pub const {name}");
    let start = source
        .find(&marker)
        .unwrap_or_else(|| panic!("parity: `{name}` item not found"));
    let tail = &source[start..];
    let end = tail
        .find("];")
        .unwrap_or_else(|| panic!("parity: `{name}` item has no closing `];`"));
    let mut ids = Vec::new();
    let mut rest = &tail[..end];
    loop {
        let Some(open) = rest.find("\"AA-RS-") else {
            break;
        };
        let after = &rest[open + 1..];
        let Some(close) = after.find('"') else {
            break;
        };
        ids.push(after[..close].to_string());
        rest = &after[close + 1..];
    }
    ids
}

fn known_rule_ids(root: &std::path::Path) -> Vec<String> {
    let path = root.join("crates/architecture-contract/src/lib.rs");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("parity: cannot read {}: {error}", path.display()));
    ids_in_const_item(&source, "KNOWN_RULE_IDS")
}

fn registry_ids(root: &std::path::Path) -> Vec<String> {
    let path = root.join("crates/architecture-analyzer/src/diagnostic.rs");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("parity: cannot read {}: {error}", path.display()));
    ids_in_const_item(&source, "RULE_REGISTRY")
}

#[test]
fn known_rule_ids_equal_registry_ids() {
    // B F-03: the exception allow-list and the canonical registry must name
    // exactly the same rule set (AA-RS-007 stays unassigned in both).
    let root = repo_root();
    let known: BTreeSet<String> = known_rule_ids(&root).into_iter().collect();
    let registry: BTreeSet<String> = registry_ids(&root).into_iter().collect();
    assert_eq!(
        known, registry,
        "KNOWN_RULE_IDS drifted from RULE_REGISTRY (no refactor allowed: update both tables together)"
    );
    let expected: BTreeSet<String> = [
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
    ]
    .iter()
    .map(|id| id.to_string())
    .collect();
    assert_eq!(
        known, expected,
        "rule set changed without updating this pin: {known:?}"
    );
}

#[test]
fn rule_id_007_stays_unassigned_in_both_tables() {
    // Negative probe: AA-RS-007 is reserved and must appear in neither
    // table, so neither exceptions nor SARIF descriptors can cite it.
    let root = repo_root();
    for id in known_rule_ids(&root)
        .iter()
        .chain(registry_ids(&root).iter())
    {
        assert_ne!(id, "AA-RS-007", "AA-RS-007 must stay unassigned");
    }
}
