# Known limitations — v0.1.0 (R4 lane F, GitHub issue #35)

Release-oriented list of what v0.1.0 cannot do or cannot prove. This file
names the limits; the analysis-scope details live in
[`limitations.md`](limitations.md) (unchanged by this lane). Anything the
engine cannot analyze is reported as `AA-RS-008` and never treated as
clean — except the single fail-open bug below, which is tracked,
reproduced, and left visible on purpose.

## Hard limits (by design, not bugs)

- **No macro expansion.** `macro_rules!` bodies are token soup to `syn`;
  non-benign macro invocations emit `macro-expansion` AA-RS-008 markers.
  `unsafe` hidden inside a macro body is invisible to the `unsafe` rule;
  the expansion-site marker is what keeps the file non-clean.
  (Provenance: `docs/limitations.md`, `tests/fixtures/oss-repro-macro-hidden`.)
- **No `include!` / build-script code.** `include!` contents are
  out-of-tree code (`UNSUPPORTED`); a present `build.rs` is inventoried
  as a gap (`build-script`).
- **No scope-aware name resolution.** Aliases apply textually at module
  granularity; a local binding shadowing an alias is recorded as
  `shadowed-alias` but sibling-function bindings can over-flag
  (fail-closed false positives possible). No trait-method dispatch, no
  proc-macro expansion.
- **No `cfg`/feature-unified resolution.** All branches are analyzed as
  written; `#[cfg]`-gated items emit `cfg-gated` AA-RS-008. Manifest
  `[target.cfg(..)]` dependencies are recorded as edges but never
  flagged.
- **No re-export attribution across crates.** Name resolution by written
  head crate; multi-hop `pub use` chains resolve alongside (not instead
  of) the written path, and ambiguous/cyclic re-exports stay UNRESOLVED.
- **Cycles are module-level only** (AA-RS-011 over `use` edges). Cargo
  forbids crate cycles; design-level module cycles are reported, but
  there is no cross-crate module-cycle view.
- **No baseline ratcheting in `check` (except coverage).** The `Baseline`
  model exists for review workflows; `check` does not consume
  `architecture.baseline.json` (no flag reads it). `--coverage-baseline`
  compares unresolved counts only: it is a ratchet annotation, not a
  finding baseline, and it never suppresses diagnostics.
- **Process-boundary detection is syntactic.** `process_policy` sees
  `Command::new` constructions through plain imports, `use ... as` aliases,
  and fully-qualified paths, but not macros, type aliases, or values built in
  another function. Hidden sites stay fail-closed via macro-expansion
  `AA-RS-008` markers under `--strict`; dynamic program names are reported as
  `AA-RS-015`, never guessed.

## Known bugs (tracked, with repro)

- **Fail-open on shadowed lib names (follow-up #22).** If a non-member
  package shares a workspace member's lib target name (observed via
  `itoa`'s dev-dependency on crates.io `itoa`), the member is silently
  never analyzed and the check passes clean. Minimal offline repro:
  `tests/fixtures/oss-repro-shadow/`; the `#[ignore]`d test
  `oss_member_with_shadowed_lib_name_is_still_analyzed` **FAILS** on
  current `main` by design (it passes once the bug is fixed). This is
  the one known case where "no findings" must not be read as clean;
  every other gap class is fail-closed (AA-RS-008).
  (Provenance: `docs/oss-trials.md`, `tests/oss_repro.rs`.)

## Toolchain / platform notes

- **MSRV is 1.89 (stable), verified with `--locked`.** The prod closure
  floor is 1.85 (`clap` family) but the dev closure (`jsonschema` →
  `uuid`/`icu`) requires 1.89, so `cargo test` needs 1.89; MSRV was set
  to the tested value rather than the aspirational one.
  (Provenance: `docs/compatibility.md`, R4-F MSRV verification below.)
- **Old-resolver compat.** `Cargo.lock` stays at `version = 3`
  (readable by old cargos); workspace `resolver = "2"` needs cargo
  ≥ 1.51 only.
- **Windows/macOS.** CI runs on all three OSes; path handling is
  exercised via unicode/case/CRLF fixtures (`tests/compat.rs`). No
  OS-specific behavior is claimed beyond that suite.

## Packaging / release notes

- `cargo package` passes for all three crates (verified, R4-F). Publish
  order, if ever approved: 1. `architecture-contract`,
  2. `architecture-analyzer`, 3. `cargo-architecture` (path deps require
  predecessors on the registry). **Nothing is published** (prohibited
  without Owner approval; names verified available only).
- Self-check status at release: `check` exits 0 (7 × AA-RS-008 warnings
  on this repo's own sources: `cfg`-gated items, unexpanded
  `serde_json::json!`); `check --strict` exits 2. The strict exit 2 is
  pre-existing and expected — our own sources contain the exact gap
  classes the tool reports — not a release blocker.

## Non-goals carried over (unchanged)

rust-analyzer APIs / Dylint backends, proc-macro expansion,
`cfg`/feature-unified resolution, trait-method dispatch, codegen, new
crates without independent responsibility, crates.io publication
without Owner approval. (Provenance: `docs/roadmap.md`.)
