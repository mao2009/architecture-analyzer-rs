# Exceptions and baselines (Lane D, R2)

Per-occurrence exceptions (contract `exceptions[]`, C# schema-v5 analog) and
the `architecture.baseline.json` ratchet for legacy violations.

## Exceptions

```jsonc
"exceptions": [
  {
    "rule_id": "AA-RS-002",
    "package": "fx_ui",
    "module": "fx_ui",
    "file": "crates/fx_ui/src/lib.rs",
    "reason": "Temporary migration shim; remove by 2026-Q3 (reviewed in arch review)."
  }
]
```

- `rule_id` (required) and `reason` (required, non-empty) identify the rule
  and record the justification. Empty or whitespace-only reasons are rejected
  at contract load (fail-closed): an exception without a reviewable reason is
  a configuration error (exit code 2), not a silent pass.
- `package` / `module` / `file` / `line` narrow the suppression. Every field
  that is present must match **exactly** — no globs, no prefixes, no
  substring matching. Absent fields are wildcards, so `{rule_id, reason}`
  alone suppresses every finding of that rule (use sparingly; prefer exact
  locations so the exception stops applying once the code moves).
- `file` is the workspace-relative path exactly as reported in diagnostics
  (e.g. `crates/fx_ui/src/lib.rs`), never an absolute path.

### What exceptions can never hide

- **Analysis gaps (`AA-RS-008`).** Even an exception naming `AA-RS-008` with
  otherwise matching fields does not suppress the finding — neither in
  default mode (warning) nor under `--strict` (error). Absence of evidence
  is not evidence of absence; gaps stay visible. There is no contract flag
  to change this.
- **Configuration errors.** Unknown fields, unknown schema versions, invalid
  globs, dangling layer references, and invalid exceptions themselves are
  `ContractError` at load time (exit code 2). They are not diagnostics, so
  they never pass through suppression.

## Module cycles (AA-RS-011)

Cargo forbids crate-level cycles, so design-level cycles live at module
granularity, within or across crates. The engine computes strongly connected
components over `use` / `pub use` edges (`mod` declarations express
containment and are excluded, as in AA-RS-002) and reports one error per
component that forms a cycle (more than one module, or a module importing
itself):

```text
error[AA-RS-011] crates/fx_cycle/src/a.rs:1: module dependency cycle detected: fx_cycle::a -> fx_cycle::b -> fx_cycle::a
```

Cycles are always enforced: there is no contract toggle (the C# edition's
`dependencyGraph.requireAcyclic` is the conceptual source; the Rust port
treats acyclicity as the default). An `AA-RS-011` finding can still be
excepted exactly like any other suppressible rule.

Precision is `CONFIRMED` when every edge of the cycle is syntactically
resolved, `POTENTIAL` when any edge is approximate (e.g. through a glob
import).

## Baseline (`architecture.baseline.json`)

The baseline ratchets legacy violations: findings captured in the baseline
do not fail the gate; findings not in the baseline are new and fail it.
The format is schema-independent — `{version, entries}` only:

```jsonc
{
  "version": 1,
  "entries": [
    { "rule_id": "AA-RS-001", "package": "fx_ui" },
    {
      "rule_id": "AA-RS-002",
      "package": "fx_ui",
      "module": "fx_ui",
      "file": "crates/fx_ui/src/lib.rs"
    }
  ]
}
```

- `version` must be `1`; anything else is a load error (fail-closed).
- Matching follows the same exact-match rule as exceptions: entry fields
  that are present must equal the finding's fields; absent fields match
  anything. `message`, when present, must equal the full diagnostic message.
- Library API (`architecture_analyzer::rules`):
  - `baseline_new_findings(diagnostics, baseline)` — findings with no
    matching entry. Gate on this being empty.
  - `baseline_stale_entries(diagnostics, baseline)` — entries with no
    matching finding. Clean these up so fixed violations do not linger.
- The baseline is a library-level comparison: the `check` CLI does not read
  a baseline file (unchanged behavior, exit codes unchanged). Workflows
  that need ratcheting compare `check --format json` output against the
  baseline with the functions above.

## Worked example

`tests/fixtures/exceptions-basic` suppresses exactly the `AA-RS-002`
module-edge finding while the `AA-RS-001` crate-edge finding for the same
dependency still fails the gate. `tests/fixtures/baseline-basic` keeps the
same violations captured in `architecture.baseline.json`: everything
matches, so `baseline_new_findings` is empty, and adding an unmatched entry
shows up in `baseline_stale_entries`.
