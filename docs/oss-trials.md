# OSS Trials (R3 lane E, GitHub issue #20)

Trial runs of `cargo-architecture check` against real Rust OSS targets to
measure behavior on code the fixture suite never sees: `no_std`,
`#[cfg]`-gated and feature-gated items, `macro_rules!` bodies, proc-macro
crates, `include!` of build-generated code, and cross-crate re-exports.

## Method (read-only)

- Each target was cloned with `git clone --depth 1` to `/tmp/oss-trials`
  (NEVER into this repo) and never modified, and no upstream PR was opened.
- Contracts live in `/tmp` (outside the clones), so the checkouts are
  byte-pristine; the clones were never written to by the tool either
  (`check` only reads sources and runs `cargo metadata`).
- Reported wall time is the `check` process elapsed time (`/usr/bin/time -v`,
  cold = first run incl. `cargo metadata` resolution, warm = immediate rerun);
  peak RSS is `Maximum resident set size` of the same run (debug binary).
- Output determinism: two consecutive `check --format json` runs per target,
  compared with `cmp` (byte-identical in all three trials).
- Each finding class below was distilled into a minimal hand-written fixture
  under `tests/fixtures/oss-repro-*/` with black-box tests in
  `tests/oss_repro.rs`. No third-party code was vendored: every fixture file
  is hand-written.

## Per-target results

| Target (role) | URL / SHA / license | Wall cold / warm | Peak RSS | Findings | UNRESOLVED (AA-RS-008) | Strict exit |
|---|---|---|---|---|---|---|
| `itoa` (single crate, `no_std`, `macro_rules!`-heavy) | <https://github.com/dtolnay/itoa> / `9339ca99a43b550b5ee36e2afe524d1c90413461` / MIT OR Apache-2.0 | 3.11 s / 0.36 s | 65.8 MB | 0 (BUG — see below) | 0 (BUG; library-level truth: 20) | 0 (BUG; should be 2) |
| `thiserror` (workspace: lib + proc-macro impl + `build.rs`) | <https://github.com/dtolnay/thiserror> / `aa7e8161d55acd7792f4e3d1d9b1b305213dfaf` / MIT OR Apache-2.0 | 3.70 s / 0.12 s | 65.9 MB | 113 (112 × AA-RS-008, 1 × AA-RS-004) | 112 | 2 |
| `serde` (workspace, feature/macro/re-export-heavy) | <https://github.com/serde-rs/serde> / `5be4690236e16d8a16d80f76703e59091ac3be2e` / MIT OR Apache-2.0 | 1.29 s / 0.75 s | 66.0 MB | 732 (717 × AA-RS-008, 4 × AA-RS-010, 5 × AA-RS-001, 2 × AA-RS-002, 2 × AA-RS-006, 1 × AA-RS-004, 1 × AA-RS-011) | 717 (517 macro-expansion, 196 cfg-gated, 2 path-attribute, 2 ambiguous-alias) | 2 |

AA-RS-008 reason mix for `thiserror` (112): `quote!` 38, `Token!` 33,
`quote_spanned!` 10, `format_ident!` 9, `#[cfg]`-gated 12,
`syn::custom_keyword!` 2, `parenthesized!`/`braced!`/`bracketed!` 1 each,
`parse_quote!`/`parse_macro_input!`/`compile_error!` 1 each, one external
glob (`pub use thiserror_impl::*`), one `include!` (`UNSUPPORTED`, the only
non-`UNRESOLVED` precision). Plus 1 × AA-RS-004: member
`thiserror_no_std_test` is outside the trial contract's layers.

## False positives / false negatives

- **False negatives (real bug, follow-up issue filed): `itoa` reports zero
  findings.** Library-level analysis of the same sources finds 10 `unsafe`
  blocks and 20 unresolved markers, but the CLI reports none — even under
  `--strict`. Root cause: the crate graph is keyed by lib target name, and
  `itoa`'s dev-dependency `criterion` pulls crates.io `itoa`, whose node
  overwrites the workspace member under key `itoa`. Zero workspace members
  remain, so nothing is analyzed and the check passes clean (fail-open).
  Minimal offline repro is committed as `tests/fixtures/oss-repro-shadow/`
  (member + excluded path package sharing one lib name); the `#[ignore]`d
  test `oss_member_with_shadowed_lib_name_is_still_analyzed` FAILS on current
  `main` and passes once the bug is fixed (follow-up: issue #22). No in-lane `src/` fix: re-keying
  the graph is not byte-trivial, and `src/` is out of lane scope.
- **`unsafe` hidden inside `macro_rules!` bodies is invisible by design**
  (documented in `docs/limitations.md`); expansion sites still emit
  `macro-expansion` markers, so the gap is fail-closed, not silent — verified
  on `itoa` (`impl_Integer!` expansions) and pinned by
  `tests/fixtures/oss-repro-macro-hidden/`. Not a false negative.
- **`serde` AA-RS-001/002/004/010 noise is contract-authoring error, not tool
  false positives:** the trial contract denied the optional
  `serde -> serde_derive` re-export edge (`serde/src/lib.rs:274`,
  `#[cfg(feature = "serde_derive")] pub use serde_derive::{...}`), omitted
  the `test_suite` member (whose lib target is named `compiletest`, not
  `serde_test_suite`), and allowed edges the test-only member never uses.
  True detections in the same run: 2 × AA-RS-006 `unsafe` in `serde_core`
  (`format.rs:16`, `ser/impls.rs:821`), 1 × AA-RS-011 module cycle in
  `serde_derive::de` (`enum_` ↔ `enum_adjacently` ↔ … — genuine mutual
  `use`s, verified by reading the files), 2 × `ambiguous-alias` on
  `StdError` (three cfg-exclusive `pub use ... as StdError` in
  `serde_core/src/de/mod.rs:127/130/133` — genuinely ambiguous without cfg
  resolution, correctly fail-closed), `#[path]` markers on
  `serde::crate_root`/`serde::macros`.
- **No false positives observed** in any trial: every CONFIRMED finding
  sampled traces to a real construct in the target sources.

## Contract authoring effort

- `itoa`: ~2 min. One layer, one crate; nothing to get wrong (the zero
  findings are the graph bug above, not the contract).
- `thiserror`: ~5 min. Three layers after inspecting workspace members;
  missed the `tests/no-std` member on the first pass (AA-RS-004 warning),
  fixable by adding one layer line.
- `serde`: ~10 min. Four layers; two authoring misses on the first pass
  (optional `serde_derive` edge direction, `compiletest` lib-name vs
  `serde_test_suite` package-name mismatch). Lesson recorded: `crates`
  patterns match the *target/lib* name as the tool sees it
  (`build_crate_graph` prefers the lib target name), so contracts over
  workspaces with renamed lib targets need `cargo metadata` target names,
  not just package names.

## Distilled repro fixtures (all hand-written, offline, lockfile-free)

| Fixture | Distilled from | Pins |
|---|---|---|
| `oss-repro-macro-hidden` | `itoa` | direct `unsafe` → AA-RS-006; `macro_rules!` def + expansion → AA-RS-008; `#[cfg(feature)] use` → AA-RS-008; strict exit 2 |
| `oss-repro-include-glob` | `thiserror` | `include!` → AA-RS-008 `UNSUPPORTED`; cross-crate glob → AA-RS-008 `UNRESOLVED`; default exit 0, strict exit 2 |
| `oss-repro-cfg-alias` | `serde_core` | cfg-exclusive duplicate aliases → `ambiguous-alias` + `cfg-gated`; strict exit 2 |
| `oss-repro-shadow` | `itoa` + `criterion` | member-shadowing fail-open (KNOWN BUG, issue #22; `#[ignore]`d failing test) |

Run: `COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/oss_repro.rs -o /tmp/oss_repro && /tmp/oss_repro`
(plus `/tmp/oss_repro --ignored` to reproduce the shadowing bug).

---

# Wave 2 (R4 lane E, GitHub issue #34)

Second trial round: two new OSS targets chosen for analytic value the wave-1
set did not cover — `anyhow` (single error-type crate, `unsafe`-heavy,
`macro_rules!` + `build.rs`) and `clap` (7-member workspace with a facade
crate, proc-macro derive member, optional dependencies, and pervasive
bare-relative `pub use` re-exports). Complements wave 1 (`itoa`/`thiserror`/`serde`);
`syn`/`tokio`/`ripgrep`/`tracing` remain untried (leftover for future lanes).

## Method (read-only)

Same protocol as wave 1: each target cloned with `git clone --depth 1` to
`/tmp/oss-trials-2` (NEVER into this repo) and never modified, and no upstream
PR was opened. Contracts live in `/tmp/oss-trials-2/contracts/` (outside the
clones), so the checkouts are byte-pristine — verified with
`git status --porcelain` (clean) and no `target/` dirs after the runs
(`check` only reads sources and runs `cargo metadata`). Wall time is the
`check` process elapsed time (`/usr/bin/time -v`, cold = first run incl.
`cargo metadata` resolution, warm = immediate rerun, debug binary); peak RSS
is `Maximum resident set size` of the same run. Output determinism: two
consecutive `check --format json` runs per target, compared with `cmp`
(byte-identical in both trials). Each new finding class was distilled into a
minimal hand-written fixture under `tests/fixtures/oss2-repro-*/` with
black-box tests in `tests/oss2_repro.rs`. No third-party code was vendored:
every fixture file is hand-written.

## Per-target results

| Target (role) | URL / SHA / license | Wall cold / warm | Peak RSS | Findings | UNRESOLVED (AA-RS-008) | Strict exit |
|---|---|---|---|---|---|---|
| `anyhow` (single crate, `unsafe`-heavy, `macro_rules!` + `build.rs`) | <https://github.com/dtolnay/anyhow> / `d31ea48` | 1.59 s / 0.13 s | 65.9 MB | 196 (115 × AA-RS-008, 80 × AA-RS-006, 1 × AA-RS-011) | 115 | 2 |
| `clap` (facade + builder/lex/derive/complete/nushell/mangen/bench workspace) | <https://github.com/clap-rs/clap> / `275db34` | 6.24 s / 1.39 s | 138.5 MB | 829 (774 × AA-RS-008, 36 × AA-RS-002, 7 × AA-RS-001, 7 × AA-RS-006, 5 × AA-RS-010) | 774 | 2 |

Both targets: MIT OR Apache-2.0. RSS is cold/warm in the same order as wall
time (`anyhow` 65.9/65.9 MB; `clap` 138.5/65.8 MB — the cold clap run pays
for `cargo metadata` graph resolution plus first-parse of the whole workspace).

AA-RS-008 reason mix for `anyhow` (115): 84 `cfg-gated`, 29
`macro-expansion`, 1 `ambiguous-alias`, 1 `build-script`. For `clap` (774):
278 `cfg-gated`, 262 `macro-expansion`, 205 `undeclared-external`, 22
`glob-reexport`, 5 `glob-import`, 2 `ambiguous-alias`.

Per-package finding counts: `anyhow` 196 all in `anyhow`; `clap_builder` 493,
`clap_derive` 186, `clap_complete` 104, `clap` 16, `clap_complete_nushell` 9,
`clap_lex` 8, `clap_mangen` 7, `clap_bench` 1 (plus 5 package-less AA-RS-010
dead-policy notes). Every workspace member was analyzed (8/8 clap members and
the single anyhow member carry findings or a clean bill through the same
pipeline — the wave-1 `itoa` member-shadowing fail-open, issue #22, does not
recur: all lib names are unique here).

## False positives / false negatives

- **False-positive `undeclared-external` on bare-relative re-exports
  (NEW BUG, follow-up: issue #36).** `clap_builder` writes re-exports in the
  idiomatic bare form (`builder/mod.rs`: `pub use action::ArgAction;`,
  `pub use range::ValueRange;`, ...) and consumes them through the parent
  (`builder/arg.rs:18`: `use crate::builder::ArgPredicate;`). All 205 markers
  of this class name real intra-crate file modules (`'arg_predicate'`,
  `'resettable'`, `'os_str'`, `'range'`, ...) on paths that compile fine.
  Mechanism: `normalize_use_path` leaves bare `module::Item` paths headless,
  so the recorded re-export target has no crate head; `resolve_reexports`
  follows the chain to that headless origin and `check_undeclared_externals`
  misreads the module name as an undeclared crate. The existing
  `resolve-reexport` fixtures only pin `crate::`-rooted re-export paths, so
  the bare form was never covered. Fail-closed (warnings, errors under
  `--strict`), never silent — but noisy. Minimal offline repro committed as
  `tests/fixtures/oss2-repro-bare-reexport/`; the `#[ignore]`d test
  `oss2_bare_relative_reexport_is_internal` FAILS on current `main` and
  passes once the bug is fixed. No in-lane `src/` fix: prefixing bare
  re-export targets with the exporting crate head is not byte-trivial, and
  `src/` is out of lane scope.
- **False-positive AA-RS-011 self-cycle on a self-import alias (NEW BUG,
  follow-up: issue #37).** `anyhow/src/lib.rs:286`
  (`pub use anyhow as format_err;`) reads as `anyhow -> anyhow` with evidence
  `use edges forming a cycle: anyhow -> anyhow` — error severity, exit 1 on
  an otherwise clean self-alias. The edge never leaves the crate, so there is
  no ordering problem. Minimal offline repro committed as
  `tests/fixtures/oss2-repro-self-import/`; the `#[ignore]`d test
  `oss2_self_import_is_not_a_module_cycle` FAILS on current `main` and passes
  once the bug is fixed. No in-lane `src/` fix (cycle-detection scope is out
  of lane).
- **`anyhow` unsafe accounting reconciles with no silent gap.** 80 ×
  AA-RS-006 `CONFIRMED` (all in `error.rs` 68, `ptr.rs` 6, `fmt.rs` 3,
  `ensure.rs` 2, `context.rs` 1) against ~106 `unsafe` token lines by `grep`:
  the delta is doc-comment mentions plus `unsafe` tokens *inside*
  `macro_rules!` bodies (`ensure.rs` `__parse_ensure!` patterns), which are
  token soup by design (documented in `docs/limitations.md`); their expansion
  sites carry `macro-expansion` markers (29). Sampled findings trace to real
  `unsafe` blocks/`unsafe impl`s/`unsafe fn`s (e.g. `ptr.rs` `Send`/`Sync`
  impls, `boxed`/`deref`/`read`). The trial contract denies `unsafe`, so
  these are contract-choice errors, not tool false positives.
- **`clap` AA-RS-001/002/010 noise is contract-authoring error, not tool
  false positives:** the trial contract omitted the real
  `clap_complete -> clap` path dependency (`clap_complete/Cargo.toml:36`) and
  the `complete`/`mangen`/`nushell -> facade` uses (`use clap::Command;` in
  `clap_complete/src/aot/generator/mod.rs:11`, etc.), and allowed edges the
  members never exercise. True detections under a wrong contract — same class
  as the wave-1 `serde` noise. The 7 × AA-RS-006 (`clap_lex/src/ext.rs`,
  `clap_lex/src/lib.rs`, `clap_complete/src/env/mod.rs`) are real `unsafe`
  blocks/functions denied by the trial contract (verified by reading the
  files). 1 × `ambiguous-alias` on `anyhow` (`StdError` cfg `std`/no-`std`
  twins, `lib.rs:271/273`) and 2 × on `clap` are genuinely ambiguous without
  cfg resolution — correctly fail-closed, same class as wave-1 `serde_core`.
- **No false negatives observed in wave 2 beyond the documented
  `macro_rules!`-body limitation** (fail-closed via expansion-site markers).
  In particular no fail-open: the two new bugs are noisy (warnings / an
  error-FP), never a clean pass on unanalyzed code.
- **Vs `cargo metadata` (without equating the two).** `cargo metadata`
  answers "what must be fetched to build" (registry + path deps, features,
  targets); the tool answers "do workspace members obey the layer
  contract" (member use-graph + policy). The cross-check here is scoped to
  three questions only: (a) every metadata member was analyzed (yes —
  findings present in all 8 clap members and the anyhow member); (b) every
  cited external edge exists in a manifest (yes — sampled `clap_complete ->
  clap`, `clap -> clap_builder/clap_derive`, anyhow's zero path deps);
  (c) no member was shadowed out of the graph (no — unlike wave-1 `itoa`).
  Counts across the two graphs are not comparable and are not compared.

## Contract authoring effort

- `anyhow`: ~2 min. One layer, one crate; the 80 `unsafe` errors are the
  contract's `deny` choice doing its job, not authoring error.
- `clap`: ~8 min. Eight layers after inspecting workspace members and
  `cargo metadata` target names; first-pass misses (no `complete -> facade`
  allow edge although the path dependency is real, dead allow edges for
  member pairs with no observed traffic) produced the AA-RS-001/002/010 noise
  above. Lesson reinforced from wave 1: read the manifests before writing
  `allow`, and expect dev-only traffic (`clap` facade's `snapbox`/`trycmd`
  dev-deps) to stay out of the normal-edge policy.

## Distilled repro fixtures (all hand-written, offline, lockfile-free)

| Fixture | Distilled from | Pins |
|---|---|---|
| `oss2-repro-bare-reexport` | `clap_builder` | bare `pub use leaf::Tool;` + consumer `use crate::mid::Tool;` → false `undeclared-external` (KNOWN BUG, issue #36; `#[ignore]`d failing test) |
| `oss2-repro-self-import` | `anyhow` | `pub use fx_self as legacy_name;` → false AA-RS-011 self-cycle (KNOWN BUG, issue #37; `#[ignore]`d failing test) |
| `oss2-repro-build-script` | `anyhow` | `build.rs` presence → AA-RS-008 `build-script`; default exit 0, strict exit 2 |

Run: `COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/oss2_repro.rs -o /tmp/oss2_repro && /tmp/oss2_repro`
(plus `/tmp/oss2_repro --ignored` to reproduce the two known bugs).

## Perf note (measurement only, no perf work)

No optimization was undertaken: realistic check pipelines are dominated by
`cargo metadata` + `syn` parsing (seconds), and per-target cold times here
(1.59 s single-crate, 6.24 s 8-member workspace with heavy macro use) show
no classification-cost anomaly. Per the no-measurement-free-optimization
rule, the 205-marker bare-reexport class is fixed by correctness work (issue
#36), not by caching. Determinism preserved (byte-identical consecutive
`--format json` runs on both targets).
