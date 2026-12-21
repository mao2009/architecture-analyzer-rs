//! Strict self-check inventory: classify every `--strict` finding on this repo.
//!
//! Lane R4/b scope (GitHub issue #31): the workspace dogfoods its own
//! contract (`cargo run -p cargo-architecture -- check --strict` from the
//! repo root). Every `AA-RS-008` gap in that self-check must carry exactly
//! one of these classes:
//!
//! - `legit-dep` — a real dependency the contract allows (not a gap at all).
//! - `false-positive` — the engine blamed innocent code (fix the engine).
//! - `unsupported` — deliberately unmodeled construct (`include!`, build
//!   scripts). Documented, never silently clean.
//! - `macro-limit` — unexpanded macro invocation. Fixed by removing the
//!   macro from our own sources with a behavior-identical rewrite, or
//!   documented with a workaround when the macro is third-party.
//! - `cfg-limit` — `#[cfg]`-gated item. All branches are analyzed as
//!   written; the gate itself is unresolvable by design. Documented.
//! - `real-violation` — a genuine contract breach (fix the code).
//!
//! Fail-closed rule: any finding NOT on the inventoried list fails this
//! test. A new gap must be classified here (and in
//! `docs/strict-selfcheck.md`) before it can pass.
//!
//! Black-box style on purpose, mirroring `tests/precision.rs`: this file
//! uses only `std` and drives the real `cargo-architecture` CLI, so it also
//! runs with `rustc --test` outside of a Cargo target graph:
//!
//! ```sh
//! STRICT_SELFCHECK_REPO_ROOT=$PWD rustc --edition 2021 --test tests/strict_selfcheck.rs -o /tmp/strict_selfcheck && /tmp/strict_selfcheck
//! ```

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// Self-check finding classes (exactly one per finding; see module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    LegitDep,
    FalsePositive,
    Unsupported,
    MacroLimit,
    CfgLimit,
    RealViolation,
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::LegitDep => "legit-dep",
            Class::FalsePositive => "false-positive",
            Class::Unsupported => "unsupported",
            Class::MacroLimit => "macro-limit",
            Class::CfgLimit => "cfg-limit",
            Class::RealViolation => "real-violation",
        }
    }
}

/// One inventoried self-check gap: where it is, why, and its class.
struct InventoryEntry {
    /// Suffix of the `file` field (repo-relative, forward slashes).
    file_suffix: &'static str,
    /// Marker substring inside the finding `message`
    /// (`(cfg-gated)`, `(macro-expansion)`, ...).
    reason_marker: &'static str,
    class: Class,
    /// Why this class (points at `docs/strict-selfcheck.md` section).
    rationale: &'static str,
}

/// R4/b inventory (GitHub issue #31). The two `macro-limit` entries were
/// `serde_json::json!` invocations in the CLI's own sources, removed by a
/// behavior-identical rewrite to explicit `serde_json::Map` construction
/// (see `docs/strict-selfcheck.md`); they must NOT reappear. The five
/// `cfg-limit` entries are `#[cfg(test)]` unit-test modules: test-only code
/// that the engine analyzes as written while flagging the unresolvable gate
/// (fail-closed, by design).
fn inventory() -> Vec<InventoryEntry> {
    vec![
        InventoryEntry {
            file_suffix: "crates/architecture-analyzer/src/diagnostic.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test module, analyzed as written",
        },
        InventoryEntry {
            file_suffix: "crates/architecture-analyzer/src/rules.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test module, analyzed as written",
        },
        InventoryEntry {
            file_suffix: "crates/architecture-analyzer/src/rust_analysis.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test module, analyzed as written",
        },
        InventoryEntry {
            file_suffix: "crates/architecture-contract/src/lib.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test modules, analyzed as written",
        },
        InventoryEntry {
            file_suffix: "crates/architecture-analyzer/src/report.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test module, analyzed as written",
        },
        InventoryEntry {
            file_suffix: "crates/architecture-contract/src/sha256.rs",
            reason_marker: "(cfg-gated)",
            class: Class::CfgLimit,
            rationale:
                "docs/strict-selfcheck.md: #[cfg(test)] unit-test module, analyzed as written",
        },
    ]
}

/// `#[cfg(test)]` modules appear once per gate attribute site; the contract
/// crate currently has two (`tests` and `lane_d_tests`), so its single
/// inventory entry above must match exactly two findings.
fn expected_match_count(file_suffix: &str) -> usize {
    if file_suffix == "crates/architecture-contract/src/lib.rs" {
        2
    } else {
        1
    }
}

fn repo_root() -> PathBuf {
    if let Ok(root) = std::env::var("STRICT_SELFCHECK_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(root) = std::env::var("PRECISION_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    // Fallback: walk up from the current directory to the workspace marker.
    let mut dir = std::env::current_dir().expect("strict-selfcheck: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!(
                "strict-selfcheck: cannot locate repository root (set STRICT_SELFCHECK_REPO_ROOT)"
            );
        }
    }
}

fn binary() -> PathBuf {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let result = BUILT.get_or_init(|| {
        let root = repo_root();
        let status = Command::new("cargo")
            .args(["build", "-p", "cargo-architecture"])
            .current_dir(&root)
            .status()
            .map_err(|error| format!("strict-selfcheck: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("strict-selfcheck: `cargo build -p cargo-architecture` failed".to_string());
        }
        let name = if cfg!(windows) {
            "cargo-architecture.exe"
        } else {
            "cargo-architecture"
        };
        let path = root.join("target").join("debug").join(name);
        if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "strict-selfcheck: built binary missing at {}",
                path.display()
            ))
        }
    });
    match result {
        Ok(path) => path.clone(),
        Err(error) => panic!("{error}"),
    }
}

/// Run the strict self-check on the repo root; returns (exit code, stdout).
fn run_strict_selfcheck() -> (i32, String) {
    let root = repo_root();
    let output = Command::new(binary())
        .args([
            "check",
            "--manifest-path",
            &root.join("Cargo.toml").to_string_lossy().into_owned(),
            "--contract",
            &root
                .join("architecture.contract.json")
                .to_string_lossy()
                .into_owned(),
            "--strict",
            "--format",
            "json",
        ])
        .output()
        .expect("strict-selfcheck: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// Split a top-level JSON array into its raw object substrings
/// (brace matching, honoring `\"` and `\\` escapes in strings).
fn split_objects(array: &str) -> Vec<String> {
    let bytes = array.as_bytes();
    let mut objects = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = None;
    for (index, byte) in bytes.iter().enumerate() {
        let byte = *byte;
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => {
                if depth == 0 {
                    start = Some(index);
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some(begin) = start.take() {
                        objects.push(array[begin..=index].to_string());
                    }
                }
            }
            _ => {}
        }
    }
    objects
}

/// Extract a `"key": "value"` string field from a raw JSON object.
/// Returns `None` when the key is absent or null; handles `\"`/`\\`.
fn string_field(object: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search = object;
    loop {
        let found = search.find(&needle)?;
        let mut rest = &search[found + needle.len()..];
        rest = rest.trim_start();
        if !rest.starts_with(':') {
            search = &rest[1.min(rest.len())..];
            continue;
        }
        rest = rest[1..].trim_start();
        if rest.starts_with("null") {
            return None;
        }
        if !rest.starts_with('"') {
            search = &rest[1.min(rest.len())..];
            continue;
        }
        let mut value = String::new();
        let mut chars = rest[1..].chars();
        loop {
            let next = chars.next()?;
            if next == '\\' {
                if let Some(literal) = chars.next() {
                    value.push(literal);
                } else {
                    return None;
                }
            } else if next == '"' {
                return Some(value);
            } else {
                value.push(next);
            }
        }
    }
}

/// Minimal finding view used for classification (file, rule, message).
#[derive(Debug)]
struct Finding {
    rule_id: String,
    file: String,
    message: String,
}

fn parse_findings(stdout: &str) -> Vec<Finding> {
    let trimmed = stdout.trim();
    assert!(
        trimmed.starts_with('['),
        "strict self-check must emit a JSON array, got: {trimmed:?}"
    );
    split_objects(trimmed)
        .iter()
        .map(|object| Finding {
            rule_id: string_field(object, "rule_id").unwrap_or_default(),
            file: string_field(object, "file").unwrap_or_default(),
            message: string_field(object, "message").unwrap_or_default(),
        })
        .collect()
}

/// Every strict self-check finding must match exactly one inventory entry
/// (fail-closed on unknowns), and every inventory entry must match its
/// expected number of findings (fail-closed on silence).
#[test]
fn strict_selfcheck_findings_match_inventory() {
    let (_, stdout) = run_strict_selfcheck();
    let findings = parse_findings(&stdout);
    let list = inventory();

    let mut unmatched = Vec::new();
    let mut hits = vec![0usize; list.len()];
    for finding in &findings {
        let mut matched = None;
        for (index, entry) in list.iter().enumerate() {
            if finding.rule_id == "AA-RS-008"
                && finding.file.ends_with(entry.file_suffix)
                && finding.message.contains(entry.reason_marker)
            {
                matched = Some(index);
                break;
            }
        }
        match matched {
            Some(index) => hits[index] += 1,
            None => unmatched.push(finding),
        }
    }

    assert!(
        unmatched.is_empty(),
        "strict self-check has UNCLASSIFIED findings (classify in tests/strict_selfcheck.rs + docs/strict-selfcheck.md): {unmatched:#?}\nfull output:\n{stdout}"
    );
    for (index, entry) in list.iter().enumerate() {
        let want = expected_match_count(entry.file_suffix);
        assert!(
            hits[index] == want,
            "inventory entry {} ({}, {}) matched {} finding(s), want {want}; a silenced gap must be re-classified, not dropped ({})",
            entry.class.name(),
            entry.file_suffix,
            entry.reason_marker,
            hits[index],
            entry.rationale
        );
    }
}

/// The `macro-limit` gaps the CLI used to report on itself
/// (`serde_json::json!` in `crates/cargo-architecture/src/main.rs`) were
/// removed by a behavior-identical rewrite to explicit `Map` construction.
/// They must not reappear: any `macro-expansion` finding in our own CLI
/// sources is a regression (class would be `macro-limit`, fix included).
#[test]
fn strict_selfcheck_no_macro_gaps_in_own_cli() {
    let (_, stdout) = run_strict_selfcheck();
    let findings = parse_findings(&stdout);
    let regressed: Vec<&Finding> = findings
        .iter()
        .filter(|finding| {
            finding.rule_id == "AA-RS-008"
                && finding
                    .file
                    .ends_with("crates/cargo-architecture/src/main.rs")
                && finding.message.contains("(macro-expansion)")
        })
        .collect();
    assert!(
        regressed.is_empty(),
        "macro-limit regression: main.rs reports macro-expansion gaps again: {regressed:#?}"
    );
}

/// While inventoried gaps remain, `--strict` must keep failing closed
/// (exit 2). Exit 0 with outstanding gaps would mean silent clean; exit 0 is
/// only acceptable once the inventory is empty (which fails
/// `strict_selfcheck_findings_match_inventory` first, forcing an explicit
/// re-classification + doc update here).
#[test]
fn strict_selfcheck_stays_fail_closed() {
    let (code, stdout) = run_strict_selfcheck();
    let findings = parse_findings(&stdout);
    if findings.is_empty() {
        panic!(
            "strict self-check is clean: re-classify (inventory + docs/strict-selfcheck.md) before accepting exit 0"
        );
    }
    assert!(
        code == 2,
        "strict self-check with {} residual gap(s) must exit 2 (fail-closed), got {code}\n{stdout}",
        findings.len()
    );
}

/// The classification vocabulary itself: every class is named so a future
/// gap can be filed under it. Counts document which classes are currently
/// empty (no legit-dep / false-positive / unsupported / real-violation in
/// today's self-check).
#[test]
fn strict_selfcheck_class_coverage() {
    let classes = [
        Class::LegitDep,
        Class::FalsePositive,
        Class::Unsupported,
        Class::MacroLimit,
        Class::CfgLimit,
        Class::RealViolation,
    ];
    let names: Vec<&str> = classes.iter().map(|class| class.name()).collect();
    assert_eq!(
        names,
        [
            "legit-dep",
            "false-positive",
            "unsupported",
            "macro-limit",
            "cfg-limit",
            "real-violation"
        ]
    );
    // Today's inventory uses cfg-limit (7 findings); macro-limit is the
    // fixed class (0 findings, guarded by regression test above).
    let list = inventory();
    let cfg_count: usize = list
        .iter()
        .map(|entry| expected_match_count(entry.file_suffix))
        .sum();
    assert_eq!(
        cfg_count, 7,
        "expected 7 cfg-limit findings, update docs if this changes"
    );
}
