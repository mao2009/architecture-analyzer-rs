# Changelog

All notable changes to `architecture-analyzer-rs` are recorded here.
Dates are commit dates on `main` (`YYYY-MM-DD`). This file was generated
from git history for the v0.1.0 release draft (R4 lane F); it is a
human-readable summary, not a machine contract.

## [Unreleased]

### Issue #72 — ARM/MMIO/XBUS trace analysis and cross-emulator diff

- `trace-diff` CLI subcommand: compares two normalized JSONL traces by
  semantic event alignment (not instruction count or timestamp) and reports
  the first divergence with field, values, and context. Exit codes 0/1/2.
- Normalized event model (`arm`, `mmio`, `xbus_cmd`, `xbus_reply`, `dipir`,
  `reset`, `exception`); timing-only fields are ignored.
- XBUS-aware normalization: seven FIFO command writes become one decoded
  command (opcode/MSF/24-bit sector count), DIPIR transitions are folded,
  and CLIO CSTAT reset writes become reset state.
- Synthetic fixtures reproduce a FIFO access while DIPIR `CURRENT` is set
  and a READ sector count written to byte 4 instead of byte 6; the diff
  localizes each to the correct event.
- `docs/trace-diff.md` documents the schema and algorithm.
- Semantic alignment now pairs XBUS replies with the command they follow, so
  a command and its response are diffed as one transaction, and ignores
  `noise` events (timing, PRNG, host I/O) instead of letting them break FIFO
  grouping or produce divergences.
- MMIO alignment is by address, with direction compared as a field; MMIO
  events render their decoded CLIO register (`clio.xbus_cmd_fifo`, ...).
- Exception diff covers kind, fault PC, LR, preferred return address
  (ARM/Thumb aware), CPSR mode, SPSR saved mode, and raw CPSR/SPSR.
- Per-trace invariant findings (`fifo_access_while_dipir_current`,
  `reply_without_command`) are included in the human and JSON reports without
  changing the equivalence verdict.

### Issue #67 — analysis coverage visibility and external-process boundary

- `rules.process_policy` (optional, additive in schema v1; absent =
  disabled): declarative external-process boundary with `allowed_layers`,
  `denied_layers` (deny wins), optional `allowed_executables`, and
  `mode` (`deny`/`warn`). Unclassified spawn sites fail closed.
- `AA-RS-014` process spawn outside the allowed boundary; `AA-RS-015`
  unresolved process spawn (dynamic/macro program name or unclassifiable
  site). `AA-RS-015` is never suppressible by an exception or baseline.
- Detection of `std::process::Command` / `tokio::process::Command`
  constructions through `Command::new`, plain imports, `use ... as`
  aliases, and fully-qualified paths. Program names are only reported from
  string literals; dynamic names are never guessed.
- Contract validation for the policy; `AA-RS-013` tamper semantics
  (widening allowed, removing denials, adding executables, downgrading mode
  = weakening).
- Coverage attribution expanded with `by_layer`, `by_package`, and
  `by_module`; `important_unresolved` now covers process-boundary gaps.
- `check --format json-report --coverage-baseline <file>`: compare coverage
  against a stored object, report new/resolved counts per reason and layer,
  and fail the ratchet on any increase (a baseline can never hide one).

### Issue #68 — common CI execution contract, fail-closed validation, adoption metrics

- `check --format json-report`: additive common result envelope
  (`schema_version`, `tool`, `outcome`, `status`, `head`, `contract`,
  `coverage`, `summary`, normalized `diagnostics`, `metrics`, `details`).
  Legacy human/JSON/SARIF output and exit codes are unchanged.
- `check --head <REV>`: HEAD evidence resolved with
  `git rev-parse --verify <rev>^{commit}` in the manifest directory; null
  (never fabricated) when there is no git metadata or the revision is
  unknown.
- `contract.digest`: dependency-free SHA-256 of the exact contract file
  bytes (NIST-vector tested) plus `contract.source`. The expected digest
  must be pinned outside the analyzed repository.
- Coverage aggregation (analyzed/skipped/not-applicable targets,
  unresolved, unsupported, `important_unresolved`, `by_reason`) derived
  from actual analysis records; no invented percentages.
- `Diagnostic.reason`: structured `AA-RS-008` reason, internal only (never
  serialized into legacy outputs).
- `check --metrics-out <PATH>`: optional local JSONL adoption record per
  run (`head`, contract digest, outcome, exit code, counts, duration); off
  by default, no network telemetry.
- `tools/analyzer-gate/analyzer_gate.py`: stdlib-only common CI gate
  implementing the section-8 fail-closed rules, with a unittest suite driven
  by fake analyzer shell scripts and a CI job.
- `docs/common-result-contract.md`: envelope, HEAD, trust boundary,
  coverage definitions, metrics, and gate usage.

## [0.1.0] — 2026-12-08 (draft)

First release. Static architecture analysis for Rust (Cargo) workspaces:
a versioned **architecture contract** (`architecture.contract.json`,
schema version 1) enforced over the Cargo dependency graph plus
`syn`-parsed module/`use` structure, with deterministic human/JSON/SARIF
output, fail-closed unresolved-analysis tracking, and exit codes
`0` clean / `1` violations / `2` config or analysis error.

### R1 — Contract, engine, CLI, fixtures (2026-12-07, #1)

- `architecture-contract`: versioned contract model with fail-closed
  validation (unknown config and unknown schema versions are errors,
  never silently clean).
- `architecture-analyzer`: Cargo graph analysis (normal / dev / build /
  renamed / optional / target-specific) plus `syn` module/`use` analysis
  (inline + file modules, `pub use`, aliases, `crate::`/`self::`/`super::`,
  visibility), rules AA-RS-001–006 and unresolved tracking AA-RS-008,
  unclassified-code policy, external-crate allow/deny lists, `unsafe`
  policy.
- `cargo-architecture`: `init` / `check` / `explain` / `graph` CLI with
  exit codes 0/1/2.
- 11 fixture workspaces, 39 tests, JSON Schema consistency tests.
- Self-applied contract (dogfooding) on this repo, EN/JA READMEs,
  C# ↔ Rust rule mapping, CI on Linux/Windows/macOS.

### Lane E — SARIF 2.1.0 output, agent guide (2026-12-07, #12)

- `check --format sarif`: SARIF 2.1.0 document with `ruleDescriptors`,
  deterministic ordering, workspace-relative locations; exit codes
  unchanged. `explain` / `graph` reject `--format sarif` (exit 2).
- `tests/cli.rs`: SARIF validity plus two real violation-rejection e2e
  probes in temp copies (exit 1): contract-deny edit (AA-RS-001) and
  `unsafe` injection (AA-RS-006).
- `docs/agent-guide.md`: agent-facing hook/CI/SARIF/fail-closed guide.
- `examples/ci-precommit`: pre-commit hook + CI SARIF snippet.
- CI `strict` job: clean fixture passes `--strict`; unresolved fixture
  exits 2 under `--strict`; temp-copy violation refused (exit 1) in
  human and SARIF forms.

### R2-A — Drift detection AA-RS-009/010 (2026-12-08, #8)

- `check_drift`: contract contradiction (allow vs deny overlap,
  self-deny, dangling layer → AA-RS-009) and dead policy (unused allow
  rule → AA-RS-010), wired into `rules::check`.

### R2-B — Scoped aliases, re-export chains (2026-12-08, #9)

- Alias rewrites scoped to the defining module; same-scope conflicts emit
  `ambiguous-alias` UNRESOLVED (fail-closed).
- `pub use` edges resolved transitively (visited-set guard, bound);
  resolved origins recorded alongside the written path; ambiguous targets
  and cycles stay UNRESOLVED. New `tests/resolve.rs` + fixtures.

### R2-C — cfg/feature/target completeness (2026-12-08, #10)

- `#[cfg]` / layout-affecting `#[cfg_attr]` items and `#![cfg]` files
  emit `cfg-gated` AA-RS-008 (analyzed as written, fail-closed);
  `#[cfg_attr(.., path = ..)]` attribution; per-edge Cargo `features`
  recorded, sorted, with deterministic sort keys.
- New `crates/architecture-analyzer/tests/cfg.rs` + fixtures
  (`cfg-gated`, `cfg-attr-path`, `cfg-features`).

### R2-D — Cycles AA-RS-011, exceptions, baseline (2026-12-08, #11)

- Tarjan SCC module-cycle check (AA-RS-011, always enforced).
- Per-occurrence `exceptions[]` with required justification: exact-match
  suppression that never hides AA-RS-008 gaps or config errors
  (AA-RS-012 unused-exception diagnostic).
- Schema-independent baseline model (`architecture.baseline.json`,
  `BASELINE_VERSION`).

### R2-F — Compatibility evidence (2026-12-08, #13)

- MSRV evidence, unicode paths, case sensitivity, CRLF handling,
  two-checkout determinism, fail-open negatives (unreadable tree,
  symlink loop → AA-RS-008, never clean).
- `tests/compat.rs` std-only black-box suite (runs via `rustc --test`).

### R3-A — MSRV 1.89, package metadata (2026-12-08, #23)

- `rust-version = "1.89"` (explicit, measured: prod closure floor 1.85
  via `clap`, dev-closure floor 1.89 via `jsonschema` → `uuid`/`icu`;
  see `docs/compatibility.md`). Path dependencies carry
  `version = "0.1.0"` requirements; `repository` inherited by all crates.
- `cargo package` passes for all three crates; publish order
  contract → analyzer → CLI. Nothing published.

### R3-B — Canonical rule registry (2026-12-08, #24, closes #14)

- `RULE_REGISTRY` (`diagnostic.rs`): one entry per implemented rule
  (AA-RS-001–006, 008–013; AA-RS-007 intentionally unassigned) with title,
  default severity, description; SARIF `ruleDescriptors` generated from
  it so descriptors cannot drift from the engine. Graph human+JSON
  outputs expose per-edge Cargo `features`.

### R3-D — Precision and fail-open hardening (2026-12-08, #26)

- Fail-closed inventory extended (new `UnresolvedUsage` markers,
  AA-RS-008, never silent passes): glob-reexport opacity,
  alias shadowing, undeclared externals, generated code
  (`build.rs` / `include!` / macro expansion), missing module files.
- Cycle member-set accuracy and output determinism pinned by
  `tests/precision.rs`.

### R3-C — Contract-tamper detection AA-RS-013 (2026-12-08, #25)

- `diff` subcommand + `contract_diff`: trusted-vs-candidate comparison
  (removed deny, widened allow, hollowed layer, added exception,
  regenerated baseline, disabled strict). Exit 0 clean / 1 weakening /
  2 unresolvable. `KNOWN_RULE_IDS` extended.

### R3-E — OSS trials (2026-12-08, #27)

- Read-only trial runs against `itoa`, `thiserror`, `serde` (cloned to
  `/tmp`, never vendored): timings, peak RSS, determinism (`cmp`
  byte-identical), per-target finding classes distilled into
  hand-written `tests/fixtures/oss-repro-*/` fixtures + `tests/oss_repro.rs`.
- Known fail-open bug filed as follow-up (#22): lib-name shadowing by a
  non-member package (`#[ignore]`d repro test fails on current `main`).
- `docs/oss-trials.md` records method and numbers.

### R3-F — Robustness (2026-12-08, #21, #28)

- Adversarial glob/snippet corpus, filesystem-check hardening, perf
  decision log (`docs/perf.md`: no compiled-pattern cache — ~2.4×
  micro-speedup saves <10 ms on realistic workloads; revisit only with
  a real-world profile).

### R4-F — Release hardening (this lane, #35)

- `tests/registry_parity.rs` (B F-03): `KNOWN_RULE_IDS` set equals
  `RULE_REGISTRY` ID set; AA-RS-007 absent from both.
- `CHANGELOG.md`, `docs/release-v0.1.0.md`, `docs/known-limitations.md`.
- Install + exit-code CLI tests; MSRV `--locked` verification
  (1.89) and `--locked`-in-CI decision; `cargo doc` clean;
  packaged-content verification.

[Unreleased]: https://github.com/mao2009/architecture-analyzer-rs/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/mao2009/architecture-analyzer-rs/releases/tag/v0.1.0
