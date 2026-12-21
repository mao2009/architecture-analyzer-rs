# Release-gate proposal (R5.1 lane C, GitHub issue #54)

Status: **ADOPTED by Owner ruling A for v0.1.0** — row 6 (`Self --strict`
 exit 0) is excluded from the must-gate list. All other rows stay KEEP.
 This document itself changes no gate: the CI workflows, contract,
 baselines, and engine behavior are untouched.

## Recommendation table

| # | Candidate release gate | Evidence today | Recommendation |
|---|------------------------|----------------|----------------|
| 1 | `cargo fmt --all -- --check` | CI `check` job, green | KEEP |
| 2 | `cargo clippy --workspace --all-targets -- -D warnings` | CI `check` job, green | KEEP |
| 3 | `cargo test --workspace` (+ `--all-features`) | CI `check` job, green | KEEP |
| 4 | `cargo build --workspace --release` | CI `check` job, green | KEEP |
| 5 | Self-check, non-strict (`check` dogfoods own contract, exit 0) | CI `check` job, green; warnings only | KEEP |
| 6 | **Self `--strict` exit 0** (`check --strict` on this repo) | Red by design: exit 2, exactly 5 `cfg-gated` AA-RS-008 residuals (see below) | **EXCLUDED (Owner ruling A adopted)** |
| 7 | Strict clean fixture exits 0 | CI `strict` job, green | KEEP |
| 8 | Strict unresolved fixture exits 2 (fail-closed) | CI `strict` job, green | KEEP |
| 9 | SARIF refuses a real violation (exit 1 + rule descriptors) | CI `strict` job, green | KEEP |
| 10 | Contract tamper gate (`diff --trusted <pinned base> --candidate … --strict`, exit 0 when unchanged-or-strengthening) | CI `strict` job; trusted base pinned per event by lane C (PR: `pull_request.base.sha`; push to main: `before`-SHA; other pushes: protected-head SHA pinned at fetch time; unresolvable base fails closed) | KEEP |
| 11 | MSRV locked (`cargo +1.89 check/test --locked`) | CI `msrv` job, green | KEEP |
| 12 | Harness `rustc --test` suites (all ten `tests/*.rs`, incl. `strict_selfcheck_ext`) | CI `harness-suites` job; audited 1:1 vs `tests/*.rs` by lane C | KEEP |

Net decision: **exclude exactly one candidate — self `--strict` exit 0
(Owner ruling A adopted) — keep everything else.**

## Why self `--strict` exit 0 is excluded

After R4/b and the R5-A investigation the self `--strict` run reports
exactly 7 findings (all `cfg-limit`: `#[cfg(test)]` unit-test-module gates
in `diagnostic.rs`, `rules.rs`, `rust_analysis.rs`, `report.rs`, and twice
in contract `lib.rs`, plus `sha256.rs`) and exits 2. R5-A proved per finding that the gated code
is analyzed as written in every impact dimension, so the gate itself stays
unresolved fail-closed: single-target cfg knowledge is never all-config
proof. Every candidate resolution weakens the check and is prohibited —
blanket `#[cfg(test)]` exclusion, marker deletion, self-check-only
exceptions, baselining to pass, or mutating sources to silence the check
(`docs/strict-selfcheck.md`; locked by `tests/strict_selfcheck.rs` and
`tests/strict_selfcheck_ext.rs::repo_strict_residuals_are_exactly_the_inventoried_cfg_test_gates`).

Gating release on self `--strict` exit 0 would therefore force a choice
between shipping nothing (the gate is red by design) and weakening the
analyzer to turn it green. Both outcomes are worse than excluding this one
candidate while keeping the fail-closed fixture gates (#8), the tamper gate
(#10), and the harness suites (#12), which already pin the same strict
machinery green where green is honestly reachable.

Revisit only when a safety-preserving per-predicate `cfg` resolution lands
(owned by no current lane): the residuals are documented, inventoried, and
pinned, never baselined away.

## Non-goals (not proposed)

- No new trusted-checker infrastructure (absent by design decision; residual
  risk stays owned by process — pinned image, branch protection,
  CODEOWNERS; see `docs/r5-investigation.md`).
- No change to `diff` legit-vs-weakening semantics: strengthening stays
  clean, any weakening fails under `--strict`.
- No change to any CI job or step: implement the table by reading this
  proposal at release time, not by editing workflows here.
