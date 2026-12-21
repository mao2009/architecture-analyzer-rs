# Strict self-check inventory (R4/b, issue #31)

The workspace dogfoods its own contract. From the repo root:

```sh
cargo run -p cargo-architecture -- check            # informational (exit 0 with warnings)
cargo run -p cargo-architecture -- check --strict   # fail-closed (exit 2 while gaps remain)
```

`--strict` turns every `AA-RS-008` analysis gap into an error. Each gap in
the self-check is classified below with exactly one class:

- `legit-dep` — a real dependency the contract allows (not a gap at all).
- `false-positive` — the engine blamed innocent code (fix the engine).
- `unsupported` — deliberately unmodeled construct (`include!`, build
  scripts). Documented, never silently clean.
- `macro-limit` — unexpanded macro invocation. Fixed by removing the macro
  from our own sources with a behavior-identical rewrite, or documented
  with a workaround when the macro is third-party.
- `cfg-limit` — `#[cfg]`-gated item. All branches are analyzed as written;
  the gate itself is unresolvable by design. Documented.
- `real-violation` — a genuine contract breach (fix the code).

Machine-checked by `tests/strict_selfcheck.rs` (run with
`STRICT_SELFCHECK_REPO_ROOT=$PWD rustc --edition 2021 --test
tests/strict_selfcheck.rs -o /tmp/strict_selfcheck && /tmp/strict_selfcheck`):
any finding not on the inventoried list fails the test, and any inventoried
entry that stops matching fails the test. Gaps are re-classified, never
silently dropped (no baseline-to-pass, no blanket allows).

## Baseline (before R4/b): 7 findings

| # | File (repo-relative) | Marker | Class |
|---|----------------------|--------|-------|
| 1 | `crates/architecture-analyzer/src/diagnostic.rs` (`#[cfg(test)]`, ~line 199) | `cfg-gated` | `cfg-limit` |
| 2 | `crates/architecture-analyzer/src/rules.rs` (`#[cfg(test)]`, ~line 772) | `cfg-gated` | `cfg-limit` |
| 3 | `crates/architecture-analyzer/src/rust_analysis.rs` (`#[cfg(test)]`, ~line 1952) | `cfg-gated` | `cfg-limit` |
| 4 | `crates/architecture-contract/src/lib.rs` (`#[cfg(test)]`, ~line 337) | `cfg-gated` | `cfg-limit` |
| 5 | `crates/architecture-contract/src/lib.rs` (`#[cfg(test)]`, ~line 587) | `cfg-gated` | `cfg-limit` |
| 6 | `crates/cargo-architecture/src/main.rs` (`serde_json::json!` template, ~line 171) | `macro-expansion` | `macro-limit` (fixed) |
| 7 | `crates/cargo-architecture/src/main.rs` (`serde_json::json!` graph JSON, ~line 557) | `macro-expansion` | `macro-limit` (fixed) |

(Line numbers are indicative; the test matches on file + marker, not line.)

## Findings 1–5: `cfg-limit` (residual, strict still exit 2)

- **Cause.** Each site is a `#[cfg(test)]` unit-test module gate. The
  engine analyzes every branch as written (test code included) and records
  the unresolvable gate as an `AA-RS-008` marker — fail-closed by design
  (see `docs/limitations.md`: "`cfg` / Cargo-feature-gated branches").
- **Fix-or-limit.** Limit, not fixable safety-preservingly from this lane:
  the gated code is real code (it runs under `cargo test`), and a blanket
  `#[cfg(test)]` exclusion would silence genuinely gated items elsewhere —
  that is contract weakening, explicitly prohibited (no macro/cfg blanket
  exclusions, no baselining to pass). The three sites outside
  `rust_analysis.rs` are additionally outside lane-B ownership (read-only).
- **Workaround.** None needed for day-to-day use: non-strict `check` still
  reports these as warnings (exit 0) and CI's non-strict self-check passes.
  `--strict` on this repo intentionally stays red (exit 2) until a future,
  safety-preserving resolution lands; see "Residual" below.

## Findings 6–7: `macro-limit` (fixed by R4/b)

- **Cause.** `crates/cargo-architecture/src/main.rs` built two JSON
  documents with `serde_json::json!` (the `init` starter-contract template
  and the `graph --format json` edge list). The engine never expands
  macros, so both invocations were inventoried as `macro-expansion` gaps —
  even though `json!` with literal keys cannot introduce module
  dependencies. The SARIF renderer in the same file already used explicit
  `Map` construction and reported no gap, proving the pattern.
- **Fix.** Replaced both `json!` invocations with explicit
  `serde_json::Map` construction (`init_template()` helper for the
  template, inline `Map` inserts for the graph edges). No logic change:
  same keys, values, and nesting (`serde_json::Map` normalizes key order
  either way, since `preserve_order` is off).
- **Proof of behavior identity.** Before/after byte comparison:
  `init` output and `graph --format json` output are byte-identical
  (`diff` clean). `tests/strict_selfcheck.rs::strict_selfcheck_no_macro_gaps_in_own_cli`
  guards against regression.
- **Workaround.** Not applicable (fixed at the source).

## Residual (release Blocker)

After R4/b, `check --strict` on this repo reported **5 findings** (all
`cfg-limit`, findings 1–5) and exited **2**; Issue #68 later added two
`#[cfg(test)]` modules, so the current count is 7 (see the final Residual
section). This is the expected,
safety-preserving state: strict exits 0 only when zero gaps remain, and
closing the `#[cfg(test)]` residuals would require either a blanket
exclusion (prohibited weakening) or per-site engine work owned by other
lanes. Do not baseline, allow, or exclude these to force exit 0.

## R5-A investigation (issue #44, AA-R5-05): per-finding analysis

Lane A investigated each of the five R4/b residuals individually (cfg syntax,
gated target, whether gated code is analyzed, module/use/API/unsafe/macro
impact, known-cfg vs complete-analysis). Method: `syn` structural parsing
of each site plus CLI-level reproduction fixtures
(`tests/fixtures/strict-cfg-testmod`, `tests/fixtures/strict-cfg-known`)
driven by `tests/strict_selfcheck_ext.rs` (black-box, `std` only, also
runnable via `rustc --test`). RED->GREEN: the suite failed before the
fixtures existed (3 failures) and passes with them (4/4), with no engine
change — the behavior under test was already correct and is now locked.

| # | Site | cfg syntax | Gated target | Gated code analyzed? | Impact if gated out |
|---|------|------------|--------------|----------------------|---------------------|
| 1 | `crates/architecture-analyzer/src/diagnostic.rs:199` | `#[cfg(test)]` (outer attr on item) | `mod tests` unit-test module | Yes — visitor recurses after flagging | test `use` + call/type paths would go unseen |
| 2 | `crates/architecture-analyzer/src/rules.rs:816` | `#[cfg(test)]` (outer attr on item) | `mod tests` unit-test module | Yes — same flagged-but-analyzed path | test `use` + call/type paths would go unseen |
| 3 | `crates/architecture-analyzer/src/rust_analysis.rs:1952` | `#[cfg(test)]` (outer attr on item) | `mod tests` unit-test module | Yes — includes `use super::*`, temp-dir `std` calls, assertions | test `use` + `std::env`/`std::fs` call paths would go unseen |
| 4 | `crates/architecture-contract/src/lib.rs:410` | `#[cfg(test)]` (outer attr on item) | `mod tests` unit-test module | Yes — same flagged-but-analyzed path | test `use` + contract-fixture call paths would go unseen |
| 5 | `crates/architecture-contract/src/lib.rs:687` | `#[cfg(test)]` (outer attr on item) | `mod lane_d_tests` unit-test module | Yes — same flagged-but-analyzed path | lane-D regression call paths would go unseen |

Proven per dimension (fixture `strict-cfg-testmod`, same `#[cfg(test)]`
shape as all five sites):

- module declarations — a gated `mod extra` with no file on disk is seen
  (`missing-module-file` naming `fx_testmod::tests::extra`, never silent);
- `use` edges — a testscope->app deny fires AA-RS-002 on both gated uses
  (`super::run`, `crate::helper::ping` recorded despite the gate);
- banned API — AA-RS-003 fires for `std::env::set_var` inside the gate;
- unsafe — AA-RS-006 fires for the `unsafe` block AND the `unsafe fn`
  inside the gate;
- macro — `macro_rules!` definition + invocation inside the gate are
  flagged `macro-expansion` (never silently expanded-or-ignored);
- the gate itself emits exactly one `cfg-gated` marker (`#[test]` helpers
  are not gates); strict exits 2.

Known-cfg vs complete-analysis (fixture `strict-cfg-known`): `test`,
`target_os`, and `feature` predicates are all engine-known (rustc-defined
or manifest-declared), yet every gated site stays unresolved — 4 markers,
strict exit 2. A dedicated test shows the host `rustc --print cfg` has
`test` unset while the `#[cfg(test)]` gate in the same run stays flagged:
single-target cfg knowledge is never all-config proof (test profile,
feature universe, and cross-target builds are unevaluated).

Rejected (prohibited) resolutions, each with the reason it stays rejected:

- blanket `#[cfg(test)]` exclusion — would silence genuinely gated items
  elsewhere (contract weakening); guarded by the ban-fires-inside-gate test.
- blanket marker deletion / self-check-only exceptions / baselining to
  pass — silence instead of analysis; the premise test
  (`repo_strict_residuals_are_exactly_the_inventoried_cfg_test_gates`) fails on
  any added, removed, or moved residual instead.
- evaluating the gate from `cargo metadata` / `Cargo.toml` features /
  `rustc --print cfg` — single-target info, not all-config proof.
- resolving `cfg(test)` as "known-off outside test builds" — conflates
  one profile with all profiles; mutually-exclusive defs must not merge.
- combinatorial all-target/all-feature evaluation — explicitly prohibited
  (explosion); private-compiler implementation likewise out of scope.
- removing `cfg` from test code to pass — mutating sources to silence the
  check; prohibited.

Related engine audit (no change, verified by probe, not by assumption):
`syn` folds an inline module's `#![cfg(..)]` inner attributes onto the
module's outer attributes, so `visit_item` flags them through the existing
`is_cfg_gate_attr` path — no silent inner-gate position exists for stable
Rust (`#[cfg]`/`#[cfg_attr]` outer items, `#![cfg]` file tops and inline
mod bodies are all covered; `cfg_attr` `path =` detection is token-level
`path`-ident-plus-`=`-punct, never substring matching). No safely
provable analysis extension remains in lane-A regions; unanalyzable stays
non-clean.

## Residual (release Blocker, confirmed by R5-A)

After R5-A and Issue #68, `check --strict` on this repo reports **7
findings** (all `cfg-limit`) and exits **2**. R5-A resolved none of the
original five, and Issue #68 added two more `#[cfg(test)]` unit-test
modules (`crates/architecture-analyzer/src/report.rs`,
`crates/architecture-contract/src/sha256.rs`) with the same
flagged-but-analyzed shape. Every candidate resolution weakens the check
(blanket/test-only treatment) or reasons from single-target info. Strict
exit 0 requires a future, safety-preserving per-predicate resolution owned
by no current lane; until then the residuals are documented here,
inventoried in `tests/strict_selfcheck.rs`, and pinned by
`tests/strict_selfcheck_ext.rs::repo_strict_residuals_are_exactly_the_inventoried_cfg_test_gates`.
Do not baseline, allow, or exclude these to force exit 0.
