# Common result contract (json-report)

Issue #68 / COMMON-F01..F08. This repository implements the shared
**analyzer-rs common result contract v1** additively: the envelope is a new
output mode and the existing human/JSON/SARIF outputs and exit codes are
unchanged.

- Envelope mode: `cargo architecture check --format json-report`
- Optional HEAD evidence: `--head <REV>` (defaults to `HEAD`)
- Optional adoption log: `--metrics-out <PATH>` (off by default, local file
  only, no network telemetry)

The envelope model lives in
`crates/architecture-analyzer/src/report.rs`; the CLI assembles it in
`crates/cargo-architecture/src/main.rs`.

## Envelope

```jsonc
{
  "schema_version": 1,
  "tool": { "name": "cargo-architecture", "version": "0.1.0" },
  "command": "check",
  "outcome": "PASS",                  // PASS|FAIL|ERROR|SKIP
  "status": {
    "state": "executed",             // executed|skipped|not-applicable|error
    "result": "pass",                // pass|fail|not-evaluated
    "reason": null                   // string when not pass/executed or HEAD is unresolved
  },
  "exit_code": 0,                    // the legacy process exit code, unchanged
  "head": { "requested": "HEAD", "resolved": "<40-hex>", "base": null },
  "contract": {
    "path": "architecture.contract.json",
    "digest": "sha256:<64 lowercase hex>",
    "source": "explicit"              // explicit|trusted|candidate
  },
  "coverage": {
    "complete": true,
    "analyzed_targets": 2,
    "skipped_targets": 0,
    "not_applicable_targets": 0,
    "unresolved": 0,
    "unsupported": 0,
    "important_unresolved": 0,
    "by_reason": {},
    "by_layer": {},
    "by_package": {},
    "by_module": {}
  },
  "summary": { "diagnostics": 0, "errors": 0, "warnings": 0, "notes": 0 },
  "diagnostics": [ /* normalized common shape, see below */ ],
  "duration_ms": 12,
  "metrics": {
    "duration_ms": 12,
    "diagnostics_total": 0,
    "by_rule": {},
    "by_severity": {},
    "unresolved_count": 0,
    "files_analyzed": 2
  },
  "details": { "unit": "workspace-member-crate" }
}
```

`details` is the contract's repo-specific extension slot; `unit` declares
what the coverage counters count.

### Normalized diagnostics

`diagnostics[]` uses the common shape: `rule_id`, `severity`
(`error|warning|note|info`), `message`, `path`, `line`, `column`,
`precision`, `contract_ref`, `evidence`. Missing values are `null`, not
omitted.

The legacy outputs are untouched:

- `--format json` is still the bare array of the legacy `Diagnostic` objects.
- `--format sarif` is still SARIF 2.1.0.
- `--format human` is unchanged.

`Diagnostic.reason` (the structured `AA-RS-008` reason copied from
`UnresolvedUsage.reason`, plus graph-identity tokens) is internal: it is
never serialized into legacy JSON/SARIF/human output. It feeds
`coverage.by_reason` only.

## Outcome derivation

`outcome` is derived from the two independent axes, never from the exit code:

| state | result | outcome |
|---|---|---|
| error | any | ERROR |
| skipped | any | SKIP |
| not-applicable | any | SKIP |
| executed | fail | FAIL |
| executed | pass | PASS |
| executed | not-evaluated | ERROR (fail-closed extension) |

A run with no workspace-member targets and no findings would be reported as
`not-applicable`/`not-evaluated` -> `SKIP` (the legacy exit code stays 0).
Note that `cargo metadata` itself rejects a zero-member virtual workspace,
so in practice that case surfaces as an `ERROR` envelope. Whether `SKIP` or
incomplete coverage is acceptable is a **gate policy** decision, not an
analyzer decision: a `PASS` with unresolved coverage is reported honestly
and the gate decides.

### ERROR envelopes

With `--format json-report`, a contract-load or analysis failure still emits
an envelope to stdout: `status.state = error`, `status.result =
not-evaluated`, `outcome = ERROR`, `exit_code = 2`, `status.reason` = the
error string, and best-effort HEAD/contract evidence (null HEAD when git
cannot resolve; digest of whatever bytes exist, empty hex if unreadable).
Stderr keeps the error message and the process still exits 2. Legacy formats
are unchanged (empty stdout), so the gate sees an explicit ERROR instead of
a missing result.

## HEAD evidence (COMMON-F02)

`--head <REV>` records the requested revision; it defaults to `HEAD`.
Resolution runs `git rev-parse --verify <REV>^{commit}` in the manifest
directory:

- success: `requested` is the revision, `resolved` is the full 40-character
  lowercase commit SHA;
- no git metadata / unknown revision / malformed output (default path):
  `requested` and `resolved` are both `null` and `status.reason` records why.

A SHA is never fabricated and `resolved` is never caller-supplied. Without
`--head`, HEAD evidence does **not** change the legacy exit code; a gate that
requires HEAD evidence rejects a null or mismatched head
(`result-head-missing` / `result-head-mismatch` / `result-stale`).

An **explicit** `--head <REV>` is a claim about the analyzed tree, so it is
validated before analysis and rejected (exit 2; `json-report` emits an ERROR
envelope) when:

- the revision cannot be resolved (`head-unresolved`), including in a
  non-git directory;
- it does not equal the checked-out `HEAD` (`head-mismatch`);
- the working tree has tracked modifications or untracked files the analyzer
  would read (`*.rs`, `Cargo.toml`, `architecture.contract.json`) —
  `head-dirty`, because the analyzed content is not the reported commit.

Untracked non-analyzed files (a metrics log, `Cargo.lock`) do not reject.

Independently of `--head`, HEAD evidence is only presented as verified when
the files the analyzer **actually read** are tracked at HEAD and unmodified.
This comparison passes paths as argv to `git ls-files --error-unmatch` and
`git diff --quiet HEAD --` (literal pathspecs), so Japanese names and names
with spaces are handled exactly, and git-ignore status is irrelevant: the
walker reads ignored Rust sources too, so an ignored-but-analyzed file is not
part of the commit. If any analyzed file is untracked, ignored, or modified:

- the default path keeps its exit code but clears `head.requested` /
  `head.resolved` and records a `head-dirty` reason, so a gate configured
  with `expected_head` is non-PASS;
- the explicit `--head` path exits 2 with an ERROR envelope.

Untracked files the analyzer does not read (logs, `Cargo.lock`, `target/`)
keep the existing behavior. The default path also withholds HEAD evidence
when any tracked file is modified or deleted (staged or unstaged), including
`Cargo.toml`/`Cargo.lock`: such changes can alter what is analyzed without
leaving a trace in the analyzed-file set.

## Trusted contract identity (COMMON-F05)

`contract.digest` is `sha256:` plus the lowercase hex SHA-256 of the exact
contract file bytes that were loaded (whitespace changes the digest even when
the parsed contract is identical). The hash is implemented dependency-free in
`crates/architecture-contract/src/sha256.rs` (NIST vectors in its tests)
because the workspace has no `sha2` dependency; adding an external crate was
not necessary.

`contract.source` is:

- `explicit` when `--contract` was supplied,
- `candidate` when the repository's default contract was loaded.

**Trust boundary:** the digest is evidence, not trust. The expected digest
must be pinned **outside** the analyzed repository (gate configuration, a
protected branch, or a signed artifact). A contract that can change its own
expected digest is not trusted. `docs/contract-tamper.md` covers the semantic
weakening diff; this digest covers byte identity.

## Coverage (COMMON-F04)

The coverage unit is one **workspace member crate** (`details.unit`).

- `analyzed_targets`: workspace member nodes analyzed. A member analysis
  error aborts the run (exit 2), so a member is never silently skipped.
- `skipped_targets` / `not_applicable_targets`: 0 for `check` today; they are
  reported explicitly so a future partial run cannot hide a skip.
- `unresolved`: `AA-RS-008` and `AA-RS-015` diagnostics with `UNRESOLVED`
  precision.
- `unsupported`: `AA-RS-008` diagnostics with `UNSUPPORTED` precision
  (e.g. `include!` out-of-tree code).
- `by_reason`: observed unresolved reason token -> count
  (`macro-expansion`, `cfg-gated`, `glob-import`, `lib-name-collision`,
  `dynamic-process-program`, `ambiguous-process-command`, ...). Only
  observed reasons appear.
- `by_layer` / `by_package` / `by_module`: the same records attributed to
  the layer of their use site / owning crate (`unclassified` when no layer
  matches), the owning package, and the obscured module when the producing
  pass knows it. Real data only.
- `complete`: true only when `unresolved == 0` and `unsupported == 0`.
  "PASS but incomplete" is legal and visible.
- `important_unresolved`: the subset of unresolved records that obscures a
  declared contract boundary. Exact definition:
  - graph-identity gaps (`lib-name-collision`, `ambiguous-target-identity`)
    always count: a crate dependency or external-crate decision cannot be
    evaluated for that edge; or
  - a source-analysis gap whose owning crate's layer appears on either side
    of a declared `allow`/`deny` rule, or to which a banned API can apply, or
    while the contract declares external-crate allow/deny lists (any hidden
    edge could be governed); or
  - the owning crate is unclassified and `unclassified.mode != "allow"`,
    or a `process_policy` is enabled (an unclassified spawn site fails
    closed); or
  - it is a dynamic or ambiguous process spawn
    (`dynamic-process-program` / `ambiguous-process-command`).
  - Unknown origin counts as important (fail-closed). `UNSUPPORTED` records
    are counted separately and are not part of this count.

`check --format json-report --coverage-baseline <file>` compares the live
coverage to a stored coverage object (or a previous report). The comparison
is reported in `coverage_diff` (`new`/`resolved` per reason and layer,
`regressed`); an increase sets the outcome to `FAIL` and the exit code to 1.
The baseline never suppresses a diagnostic, so it cannot hide an increase.

No percentage is ever computed or emitted.

## Adoption metrics (COMMON-F08)

`metrics` carries `duration_ms`, `diagnostics_total`, `by_rule`,
`by_severity`, `unresolved_count`, and `files_analyzed` (distinct source
files observed in analysis records). `duration_ms` is measured wall time and
is excluded from determinism guarantees.

`--metrics-out <PATH>` appends one JSONL record per run (off by default):

```jsonc
{"schema_version":1,"timestamp_unix_ms":0,"head":{...},"contract_digest":"sha256:...",
 "outcome":"PASS","exit_code":0,"duration_ms":12,"diagnostics_total":0,
 "by_rule":{},"by_severity":{},"unresolved_count":0,"files_analyzed":2}
```

It is a local file only; there is no network telemetry. Process metrics
(review rounds, false positives, follow-up transfers) are not inferred by the
analyzer; a gate or review process records them.

## Common CI gate (COMMON-F06/F07)

`tools/analyzer-gate/analyzer_gate.py` (Python 3 standard library only)
consumes envelopes plus a gate configuration and applies every rule from
section 8 of the common contract:

```sh
cargo run -p cargo-architecture -- check --format json-report > architecture-envelope.json
python3 tools/analyzer-gate/analyzer_gate.py --config gate.json
```

```jsonc
{
  "schema_version": 1,
  "expected_head": "<40-hex or null>",
  "analyzers": [
    {
      "id": "cargo-architecture",
      "result": "architecture-envelope.json",
      "required": true,
      "allow_skip": false,
      "trusted_contract_digest": "sha256:<64 hex>",
      "max_important_unresolved": 0
    }
  ]
}
```

Fail-closed rules (all reasons are listed, never just the first):

1. envelope file missing / not JSON -> `result-missing` / `result-corrupt`
2. unknown `schema_version` -> `result-unknown-schema`
3. `tool.name` != configured `id` -> `result-wrong-tool`
4. missing or out-of-vocabulary `status`/`outcome`, or `outcome` is not the
   derivation of `status.state` x `status.result` (§3) ->
   `result-invalid-status`
5. required analyzer with outcome `ERROR` / `SKIP` / `FAIL` ->
   `result-error` / `result-skip` / `result-fail`. `SKIP` is allowed with
   `allow_skip: true`; `required: false` makes the analyzer optional, so its
   `SKIP` and `FAIL` are allowed regardless.
6. expected head set and `head.resolved` null or different ->
   `result-head-missing` / `result-head-mismatch`
7. trusted contract digest differs -> `result-contract-tampered`
8. `important_unresolved > max_important_unresolved` -> `result-coverage`
9. analyzer configured twice -> `config-duplicate`
10. recorded exit code disagrees with the outcome -> `result-exit-inconsistent`
11. a 40-hex `head.requested` disagrees with the expected head while
    `head.resolved` matches -> `result-stale`

The gate prints a JSON report to stdout and a human summary to stderr:
`{outcome, exit_code, analyzers:[{id, outcome, reasons[]}], reasons[]}`.
Exit codes: `0` PASS, `1` FAIL, `2` configuration error.

Rule 4 validates the state/result pair through the §3 derivation. Note that
§3 defines `skipped`/`not-applicable` -> `SKIP` for *any* result, so a
`skipped` + `pass` pair with `outcome: SKIP` is accepted; the gate does not
invent a stricter pairing rule than the shared contract. A contradictory
`outcome` (e.g. `state:error` + `outcome:PASS`) is rejected.

The gate is provisional in-repo tooling. Creating a shared cross-analyzer
repository is an Owner decision (Issue #68) and is not done here.

## Testing

- `crates/cargo-architecture/tests/cli.rs`: envelope shape, HEAD evidence
  (including non-git nulls), digest byte-tracking, legacy JSON unchanged,
  metrics JSONL append/off-by-default.
- `crates/architecture-analyzer/src/report.rs` unit tests: outcome
  derivation, coverage/important aggregation, metrics, strict round-trip.
- `crates/architecture-contract/src/sha256.rs`: NIST vectors.
- `tools/analyzer-gate/tests/`: fake analyzer shell scripts for every gate
  rule (missing/corrupt/unknown schema/wrong tool/invalid status/required
  SKIP/required ERROR/head missing/head mismatch/digest mismatch/coverage/
  duplicate config/exit inconsistency/stale/all-pass), run in CI.
