# Compatibility notes (lane R2/f)

Scope: cross-platform source handling, fail-closed analysis gaps, packaging
baseline, and MSRV evidence for `architecture-analyzer-rs`. No production
behavior was changed in this lane; this file records what was verified and
what remains open.

## Compat suite

`tests/compat.rs` is a `std`-only black-box suite. It drives the real
`cargo-architecture` CLI and `cargo` itself, so it runs without a Cargo
target graph:

```sh
COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/compat.rs -o /tmp/compat && /tmp/compat
```

(`cargo test --workspace` does not discover it: the workspace root is a
virtual manifest with no owning package, so `tests/*.rs` there belongs to no
target. The command above is the canonical invocation.)

RED state (fixtures absent): 5 failed / 3 passed.
GREEN state (fixtures present): 8 passed / 0 failed.

## Fixture matrix

| Fixture | Covers | Expected CLI verdict |
|---|---|---|
| `tests/fixtures/unicode-path` | Non-ASCII file name (`src/café.rs`) analyzed end to end | exit 1, `AA-RS-003`, file path byte-intact |
| `tests/fixtures/case-sensitive` | Mixed-case modules (`BaseApi`, `FeatureBox`) classified against exact-case layer patterns | exit 1, `AA-RS-002`, no `AA-RS-004` |
| `tests/fixtures/deep-nesting` | 5-level `mod.rs` nesting, finding at `a/b/c/d/e/leaf.rs` | exit 1, `AA-RS-003` with full leaf path |

Each fixture is lockfile-free by repo convention
(`tests/fixtures/**/Cargo.lock` in `.gitignore`) and is copied
to a temp dir before every run, so the committed tree is never mutated.

CRLF coverage is generated at test time (`crlf_sources_match_lf_sources`
converts a `deep-nesting` copy to CRLF and requires byte-identical
diagnostics). Rationale: committing CRLF bytes is fragile under git
line-ending normalization; generating them keeps the coverage real on every
checkout. Two-checkout determinism (`two_checkouts_are_byte_identical`)
additionally asserts no absolute checkout path leaks into JSON output.

## Fail-closed gaps (never clean)

- Unreadable directory (`chmod 0o000` subdir): `walk-error` → `AA-RS-008`
  warning by default, error (exit 2) under `--strict`. Skipped when the
  process reads through `0o000` (e.g. root); the skip is behavioral, not
  username-based.
- Symlink loop (`src/loop.rs -> .`, `src/alias.rs -> lib.rs`):
  `symlink-skipped` → `AA-RS-008` warnings, exit 0 (Unix only).
- Known adjacent behavior (unchanged, owned elsewhere): a directly
  unreadable *file* (readable dir, `0o000` file) aborts source analysis with
  a hard error instead of an `UNRESOLVED` marker. That is still fail-closed
  (never reported clean) but surfaces as exit 2, not `AA-RS-008`.

## Packaging baseline (`cargo package` / `cargo publish --dry-run`)

- `cargo package --list -p <crate>` passes for all three crates
  (asserted in-suite).
- Manual snapshot (2026-12-07, rustc 1.100.1 / cargo 1.100.1):
  `cargo publish --dry-run`: `architecture-contract` passes;
  `architecture-analyzer` and `cargo-architecture` fail with
  "all dependencies must have a version requirement specified ...
  `architecture-contract` / `architecture-analyzer` does not specify a
  version". Adding `version` requirements to the path dependencies (and
  deciding publish order) is a manifest decision for another lane; it is
  intentionally not changed here.

## MSRV 1.70 verification (real toolchain)

`rustup toolchain install 1.70` succeeds; `cargo +1.70` / `rustc +1.70`
report 1.70.0. The workspace does **not** verify under 1.70 with the shipped
manifests and lockfile:

1. Full `cargo +1.70 check --workspace`: dependency resolution fails
   (`js-sys` `dep:`-syntax feature via the `jsonschema 0.33` dev-dependency
   tree; cargo 1.70 cannot resolve the current lockfile).
2. With dev-dependencies stripped in a `/tmp` scratch copy: resolution then
   fails on edition-2024 transitive manifests (`windows-sys 0.101.0` via
   `anstyle-wincon`, pulled by `clap` 4.5-era `anstream`), which cargo 1.70
   cannot parse.
3. Progressive era-pinning in scratch (clap `=4.4.18`, quote 1.0.36,
   unicode-ident 1.0.12, ryu 1.0.15, cargo-platform 0.1.2, camino 1.1.6,
   thiserror 2.0.0): still blocked (`syn 2.0.119` requires
   `proc-macro2 ^1.0.91` → rustc 1.71+, plus `serde`/`serde_derive` version
   interplay).
4. First-party sources show no post-1.70 language or `std` API usage by
   inspection (`Option::is_some_and` is exactly 1.70; `let-else` is 1.65;
   inline format captures are 1.58); the blocker is the dependency closure,
   not the crate code.

Verdict: `rust-version = "1.70"` is currently aspirational. Reaching it needs
dependency version pins (manifest edits) or a deliberate, explicit MSRV
decision — both out of scope for this lane, and the MSRV was **not** raised
silently: nothing under `crates/*/src` or any manifest was touched.

## Leftover / for the supervisor

- Decide the permanent home of `tests/compat.rs` (workspace-root file per
  this lane's tasking vs. a crate integration target wired into
  `cargo test`). The file as committed runs via the documented
  `rustc --test` invocation.
- Path-dependency `version` requirements for `cargo publish` (analyzer, CLI).
- Era-pinning dependencies (or raising MSRV explicitly) for a true 1.70 CI
  job; the `jsonschema` dev-dependency tree is the largest blocker.

## MSRV decision (lane R3/a): 1.70 -> 1.89 (explicit, measured)

`rust-version` was raised `1.70` -> `1.89` in the workspace root
(`Cargo.toml` `[workspace.package]`; inherited by all three crates).
First-party sources remain 1.70-clean (no post-1.70 language or `std` API
use, per the R2 inspection); the raise is entirely dependency-driven and
is recorded here instead of done silently.

### Prod vs dev survey (shipped lockfile, `cargo metadata` declared `rust_version` maxima)

| Closure | Floor | Driven by |
|---|---|---|
| prod (`cargo check`/`cargo build`: normal+build edges from all three crates) | **1.85** | `clap 4.6.10` family (`clap`/`clap_builder`/`clap_derive`/`clap_lex`); next `cargo-platform 0.1.9` (1.78), `thiserror 2.0.21` (1.77) |
| dev-only (via `jsonschema 0.33` dev-dep of `architecture-contract`, used only by `crates/architecture-contract/tests/schema.rs`) | **1.89.0** | `uuid 1.29.3` (via `uuid-simd`); next `icu_* 2.4.0` (1.88), `idna_adapter 1.2.2` (1.86), `tokio`/`getrandom`/`hyper-util` (1.85) |

`uuid`, `icu_*`, `reqwest`, `tokio` enter the graph **only** through the
`jsonschema` dev-dependency (verified with `cargo tree -i`).

### jsonschema replace / pin / raise comparison (measured in `/tmp` scratch copies)

| Option | Prod floor | Dev floor | Verdict |
|---|---|---|---|
| status quo (`jsonschema 0.33`) | 1.85 | 1.89.0 (`uuid`) | baseline |
| pin `jsonschema =0.28.0` (fresh resolve) | 1.85 | 1.89.0 (`uuid`/`icu` persist) | **rejected**: manifest churn with zero MSRV gain |
| pin `jsonschema =0.18.0` (fresh resolve) | 1.85 | 1.89.0 (`uuid`/`icu`/`time` persist) | **rejected**: same, plus a stale validation dependency |
| replace `jsonschema` (drop dev-dep, hand-rolled schema check) | 1.85 | -> 1.85 | **not available to this lane**: requires editing `crates/architecture-contract/tests/schema.rs`, which is outside owned files (read-only). Recommended for a follow-up lane if MSRV 1.85 is ever wanted. |
| **raise MSRV to 1.89 (chosen)** | covered | covered | explicit raise with reasons recorded here |

### Real-toolchain verification

- `cargo +1.85 check --workspace --locked` (scratch copy with
  `rust-version = "1.85"`): **passes** — prod floor 1.85 confirmed real,
  not just declared.
- `cargo +1.85 test --workspace --locked --no-run` (same scratch):
  **fails closed** — `rustc 1.85.1 is not supported by ...
  icu_collections@2.4.0 requires rustc 1.88 ...` (and `uuid` 1.89).
  This is why 1.85 was not chosen: the task requires build **+ test**
  under the chosen MSRV.
- `cargo +1.89 check --workspace --locked`: **passes**.
- `cargo +1.89 test --workspace --locked`: **passes** — 98 passed / 0 failed
  across all suites (18+21+6+13+7+13+4+16).
- `cargo +1.70 check --workspace --locked` (pre-change baseline): **fails**
  (`js-sys` `dep:`-syntax feature via the old dev tree; cargo 1.70 cannot
  resolve the shipped lockfile). Kept as the RED record.
- Latest stable (`rustc 1.100.1`): full gates pass — see lane report
  (`fmt --check`, `clippy --workspace --all-targets --all-features`,
  `test --workspace --all-features`, `build --workspace --release`,
  dogfood self-check exits 2 as pre-existing/expected).

### Packaging / publish order (same lane)

- Path dependencies now carry `version = "0.1.0"` requirements
  (`architecture-contract` in analyzer, `architecture-analyzer` in CLI),
  and all three crates inherit `repository` from the workspace. RED was
  `cargo publish --dry-run` failing for analyzer and CLI
  ("dependency does not specify a version"); GREEN is `cargo package`
  (with verify build of the packaged bytes) passing for all three
  crates in one invocation, plus `cargo publish --dry-run` passing for
  `architecture-contract` (full verify+build, 6 files).
- Analyzer/CLI single-package `--dry-run` now gets past manifest
  verification and stops only at the registry lookup of its unpublished
  predecessor (`no matching package named architecture-contract ...
  location searched: crates.io index`). Required publish order:
  1. `architecture-contract` 2. `architecture-analyzer`
  3. `cargo-architecture`. Nothing has been published (prohibited).

### Cargo.lock handling (old-resolver compat)

- `Cargo.lock` stays at `version = 3` (readable by old cargos; v4 would
  require cargo >= 1.78 to parse). The manifest edits in this lane
  (version reqs on path deps, `repository`, `rust-version`) change no
  resolved versions, so the lockfile is untouched by `cargo` here.
- Workspace `resolver = "2"` is unchanged (needs cargo >= 1.51 only).
  Note: no cargo older than the declared MSRV can be expected to build
  this workspace; the lockfile note above is about *parseability*, not
  buildability under old toolchains.
