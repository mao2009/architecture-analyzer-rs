# Roadmap (post-R1)

R1 delivered: contract model + validation, Cargo graph analysis, `syn` module/`use`
analysis, six rule families + unresolved tracking, CLI (`init`/`check`/`explain`/`graph`),
deterministic human/JSON output, fixture suites, self-application, CI on three OSes.

Deferred items, each an independent follow-up issue. No priority order is final;
Owner decides sequencing.

## R2 candidates (parallelizable)

1. **Per-occurrence exceptions with justification** — C# schema-v5 `exceptions`
   analog: exact rule + location tuples with required reason text, reviewable in PRs.
2. **Module dependency cycle detection** — Cargo forbids crate cycles; detect
   design-level module cycles within/across crates (C# AARC011 analog over the
   explicit allow-graph).
3. **Contract drift lint** — warn on layers/rules/banned entries that match
   nothing (cf. C# issue #76: silently-disabling entries). Prevents dead policy.
4. **Baseline file** — `architecture.baseline.json` ratcheting for legacy
   violations (C# baseline analog, schema-independent `{version, entries}`).
5. **SARIF output** — CI-native reporting (`--format sarif`); check against
   existing C# SARIF/ErrorLog conventions first.
6. **Compiled glob-pattern cache** — `glob_match` currently recompiles patterns
   per classification; cache compiled patterns per contract load (perf only).
7. **Scope-aware alias resolution** — record `from_module` per alias use site
   instead of the current crate-global textual rewrite.
8. **`#[cfg_attr(path)]` detection** — extend the `#[path]` handling to
   conditional attributes.
9. **Agent-hook integration** — machine-readable feedback loop for AI coding
   agents (cf. C# issue #86 discussion); SARIF/ErrorLog-compatible output is
   the prerequisite.

## Explicitly out of scope until a proven need exists

- rust-analyzer internal APIs or Dylint-based semantic backend (R1 uses stable
  `syn`; revisit only when false-positive/negative data demands it).
- Proc-macro expansion, `cfg`/feature-unified resolution, trait-method dispatch.
- New crates (`diagnostics`, `baseline`, `validator`, `testing`, `codegen`):
  split only on independent responsibility + public API.
- crates.io publication: Owner approval required; names verified available
  (`architecture-analyzer`, `architecture-contract`, `cargo-architecture`).
