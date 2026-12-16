# Drift detection: dead policy and contradictions (AA-RS-009 / AA-RS-010)

Lane A (R2, GitHub issue #2). Implementation:
`crates/architecture-analyzer/src/drift.rs` (`check_drift`),
tests in `crates/architecture-analyzer/tests/drift.rs`,
fixtures in `tests/fixtures/drift-*/`.
The module is wired into `lib.rs` (`pub mod drift`) and invoked from
`rules::check`, so drift findings ship with every `check` run.

## Rule IDs

| ID | Name | Severity | Meaning |
|---|---|---|---|
| AA-RS-009 | contradiction | always `Error` | The contract disagrees with itself and cannot mean what it says. |
| AA-RS-010 | dead policy | `Warning`, `Error` under `strict` | A permission that never matches anything observed and silently rots. |

## AA-RS-009: contradictions

Reported when:

1. **Allow/deny overlap** — the same `from -> to` pair appears in both
   `rules.allow` and `rules.deny`. Explicit `deny` wins (see
   `Contract::is_layer_dependency_allowed`), so the `allow` entry is actively
   misleading. One finding per overlapping pair.
2. **Self-deny** — a `deny` rule with `from == to`. References within one
   layer are always allowed, so a self-deny can never be satisfied.
3. **External allow/deny overlap** — a crate listed in both
   `denied_external_crates` and `allowed_external_crates`. Deny wins in
   practice, so the allow-list entry misleads. One finding per crate.
4. **Dangling layer reference** — an `allow`/`deny` endpoint naming a layer
   that does not exist. `Contract::validate` already rejects these for parsed
   contracts; drift analysis reports them fail-closed so programmatically
   built contracts (which can bypass validation) never pass silently.

Contradictions are always errors, including in non-strict mode: a
self-inconsistent contract is broken, not untidy.

Contradictions are **not** parse errors: the `drift-contradiction` fixture
contract validates under both the JSON Schema and the contract model (see the
appended cases in `crates/architecture-contract/tests/schema.rs`). Drift
analysis owns the contradiction, not parsing.

## AA-RS-010: dead policy

Reported when an `allow` rule never matches an observed dependency edge between
its two layers:

- The observed layer pairs come from the `cargo_metadata` graph (direct edges
  declared in member manifests; any of `Normal`/`Dev`/`Build` kind counts —
  an `allow` exercised even by a dev-dependency is still exercised) **and**
  from module-level `use`/`pub use` edges in the analyzed sources. Module
  edges are classified with the same `layer_of_module` logic AA-RS-002 uses,
  so a modules-only layer (a layer whose patterns match modules but no crate)
  can exercise an `allow` even though it can never be the source of a crate
  edge. `mod` declarations express containment, not a layer reference, and are
  excluded exactly as AA-RS-002 excludes them. Both ends of a module edge must
  resolve to a layer to count. Module edges count regardless of precision and
  of `cfg` gating, matching AA-RS-002's enforcement: a `Precision::Unresolved`
  edge (for example an external glob `use`) still counts when both ends
  classify, and a `cfg`-gated `use` still counts because the gate is reported
  separately as AA-RS-008, not treated as a reason to drop the edge.
- Edges whose target is external or unclassified are not layer pairs and
  never satisfy an `allow` (they are covered by AA-RS-004/AA-RS-005).
- A **redundant self-allow** (`from == to`) is dead: same-layer references
  need no permission.
- A **duplicate `allow`** (same pair twice) is dead: the copy adds nothing.
- A contradicted `allow` (AA-RS-009) is excluded from dead-policy analysis:
  it is misleading, not merely unused — one finding, not two.

Severity is `Warning` by default so a stale permission does not break the
build; under `strict` it escalates to `Error` (fail-closed hygiene for CI).
An empty dependency graph never reads as clean: with nothing observed, every
non-implicit `allow` is reported dead.

Note the asymmetry: `deny` rules are preventive, so the absence of a matching
edge is success, not deadness. Only `allow` rules can be dead.

## Determinism

Findings are sorted with `sort_diagnostics` (by rule ID, file, line, column,
message), so repeated runs over the same workspace are byte-identical.

## Limitations (not implemented)

- `banned_apis` duplicates/overlaps and empty-layer analysis are out of scope.
