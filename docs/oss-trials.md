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
