# Release notes draft — v0.1.0 (R4 lane F, GitHub issue #35)

Status: **draft**. No tag, no publish, no release was cut in this lane
(prohibited). This file records what v0.1.0 would contain, the
verification evidence, and the audit findings for the Owner's release
decision.

## What ships

First release of `architecture-analyzer-rs`: contract-as-code static
analysis for Rust workspaces. Three crates (`architecture-contract`,
`architecture-analyzer`, `cargo-architecture`), version 0.1.0, edition
2021, MSRV 1.89, MIT. Rules AA-RS-001–006, 008–013 (AA-RS-007
intentionally unassigned); CLI `init` / `check` / `explain` / `graph` /
`diff`; output formats human / JSON / SARIF 2.1.0; exit codes 0 clean,
1 violations, 2 config/analysis error. Full history:
[`CHANGELOG.md`](../CHANGELOG.md). Known limits:
[`known-limitations.md`](known-limitations.md).

## Verification evidence (measured in this lane)

| Check | Command | Result |
|---|---|---|
| Registry parity (B F-03) | `COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/registry_parity.rs -o /tmp/registry_parity && /tmp/registry_parity` | **2 passed / 0 failed** (`KNOWN_RULE_IDS` == `RULE_REGISTRY` == 12 IDs; AA-RS-007 in neither). RED shown first with a drifted expectation (1 failed), then GREEN. |
| Install path | `cargo install --path crates/cargo-architecture --root <tmp> --offline` + installed binary `--version` + `check` on `tests/fixtures/clean` | install exit 0, `--version` exit 0 (`cargo-architecture 0.1.0`), clean check exit 0. Pinned by `r4_install_from_path_then_checks_clean_fixture`. |
| Exit codes (new pins) | `cargo test -p cargo-architecture --test cli r4_` | **5 passed / 0 failed**: strict-clean exit 0, missing manifest exit 2, `explain`/`graph` reject `--format sarif` exit 2, `diff` with missing files exit 2. |
| `cargo doc` | `cargo doc --workspace --no-deps` | exit 0, **zero warnings**. |
| Packaged content | `cargo package -p <each> --list` | contract 7 files, analyzer 14, CLI 5 (each: `.cargo_vcs_info.json`, `Cargo.lock`, `Cargo.toml`, `Cargo.toml.orig`, sources + tests). No fixtures, examples, or target dirs leak into any package. Zero warnings. |
| Packaged build (MSRV) | `cargo +1.89 package -p architecture-contract --locked` | **passes** (verify build of packaged bytes, `.crate` produced). analyzer/CLI stop at the unpublished-predecessor registry lookup — pre-existing, expected (publish order below; publishing prohibited). |
| MSRV check | `cargo +1.89 check --workspace --locked` | **passes**. |
| MSRV test | `cargo +1.89 test --workspace --locked` | **passes: 137 passed / 0 failed** across all suites (25+21+6+11+13+9+7+13+7+4+21, plus 3 empty doc-test targets). |
| Feature matrix | `grep '^[features]' crates/*/Cargo.toml Cargo.toml` | **no `[features]` tables exist** — there is nothing to matrix; `--all-features` in gates is a proven no-op. |
| Self-check | `cargo run -p cargo-architecture -- check` (worktree root) | exit **0** (5 × AA-RS-008 warnings on own sources: `#[cfg(test)]` module gates; `serde_json::json!` sites removed in R4-B). `--strict` exits **2** — pre-existing, expected (own sources contain the reported gap classes); excluded from must-gate per Owner ruling A (adopted), documented residual, not a blocker, not baselined. |

## README / LICENSE / metadata audit (read-only; no files changed)

- **README.md rules table vs registry:** 12 rows (AA-RS-001–006,
  008–013) + "AA-RS-007 is intentionally unassigned" — matches
  `RULE_REGISTRY` and `KNOWN_RULE_IDS` exactly. Install section's
  `cargo install --path crates/cargo-architecture` verified working
  (see above). Status header still says "(R1)" — stale label, flagged
  for Owner (not changed: outside lane ownership).
- **README.ja.md:** Japanese translation present; parity with the EN
  rules table not re-verified in this lane (flagged, not changed).
- **LICENSE:** MIT, `Copyright (c) 2026 mao2009` — matches
  `license = "MIT"` in all manifests. No license text drift.
- **Metadata (workspace + 3 crates):** `version 0.1.0` everywhere,
  `edition 2021`, `rust-version 1.89`, `license MIT`, `repository`
  inherited, `description` present on all three (crates.io minimums
  satisfied). No `keywords` / `categories` / `homepage` /
  `documentation` keys — optional on crates.io; `cargo package` emits
  zero warnings as-is. No action required for a v0.1.0 tag; adding
  keywords is Owner's call at publish time.
- **Path-dependency versions:** analyzer → contract and CLI → analyzer
  carry `version = "0.1.0"` requirements (R3-A), so registry builds
  resolve in publish order 1. contract, 2. analyzer, 3. CLI.

## Decision: `--locked` in CI (this lane's call, documented)

**Keep `--locked` in the MSRV job (already there), do not extend it to
the stable jobs.** Rationale, measured:

- The MSRV job pins `toolchain: 1.89` *and* `--locked`; together they
  prove the shipped lockfile resolves and builds under the oldest
  supported toolchain. Dropping `--locked` there would let CI float to
  newer deps and silently void the MSRV guarantee.
- The stable `check` job intentionally floats (no `--locked`) so it
  catches breakage against new dependency releases early. Locking it
  would trade early-warning for reproducibility we already get from the
  committed `Cargo.lock` + MSRV job.
- No workflow file was edited in this lane (outside ownership); if the
  Owner agrees, no change is needed — CI already matches this decision
  (`cargo check --workspace --locked` / `cargo test --workspace --locked`
  under 1.89, unlocked on stable).

## Release checklist for the Owner (not done here)

- [ ] Tag `v0.1.0` (prohibited in-lane).
- [ ] `cargo publish` in order contract → analyzer → CLI (prohibited
  in-lane; names only verified available).
- [ ] Optional: `keywords`/`categories` in crate manifests; refresh the
  "(R1)" status label in README.md; re-verify README.ja.md parity.
- [ ] Follow-up #22 (shadowed-lib-name fail-open) stays open and is
  disclosed in `known-limitations.md` — do not present v0.1.0 as
  fail-closed for that case.
