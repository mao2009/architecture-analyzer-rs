# Agent guide: enforcing the architecture contract in automation

This guide is for AI coding agents (and humans wiring up bots): how to run
`cargo architecture` in pre-commit hooks and CI, how to read its output —
including SARIF — and how to verify that a refusal is real.

The contract file (`architecture.contract.json`, schema version 1) is the
single source of truth. Full field reference:
[contract-reference.md](contract-reference.md). What analysis can and cannot
prove: [limitations.md](limitations.md).

## Commands an agent needs

```sh
cargo architecture check                       # exit 0 clean, 1 violations, 2 config/analysis error
cargo architecture check --format sarif        # same exit codes, SARIF 2.1.0 on stdout
cargo architecture check --format json         # same exit codes, diagnostic array on stdout
cargo architecture check --format json-report  # same exit codes, common result envelope (additive)
cargo architecture check --format json-report --head "$GITHUB_SHA" --metrics-out metrics.jsonl
cargo architecture check --strict              # unresolved analysis becomes an error (exit 2)
cargo architecture explain                     # human/JSON summary of layers and rules
cargo architecture graph --format json         # crate dependency edges
```

`--format sarif` is only supported for `check`. `explain` and `graph` reject
it with exit 2.

## Exit codes (the whole protocol)

| Exit | Meaning | Agent action |
|---|---|---|
| 0 | Check passed. Warnings allowed. | Proceed. |
| 1 | Architecture violations found. | Block the change; report the `AA-RS-*` findings. |
| 2 | Bad contract, unreadable manifest, unsupported flag, or `--strict` analysis gaps. | Block; fix configuration or mark the gap. |

Never treat exit 2 as clean. Never treat "no findings on an unanalyzable
file" as clean either: unanalyzable code is reported as `AA-RS-008`
(`UNRESOLVED` precision), which is a warning by default and an error under
`--strict`. That is the fail-closed rule: **absence of findings on
unanalyzed code proves nothing.**

The `json-report` envelope keeps the same exit codes but adds an explicit
`outcome` and `coverage` so a gate can distinguish "clean" from "clean but
incomplete". See [common-result-contract.md](common-result-contract.md).

Coverage is attributed from real records only: `by_reason`, `by_layer`,
`by_package`, and `by_module`. `important_unresolved` counts gaps that obscure
a declared boundary (dependency rule, banned API, external-crate list, or a
process policy). `check --format json-report --coverage-baseline <file>`
compares against a stored coverage object and reports new/resolved counts; any
increase fails the ratchet (exit 1) and is never hidden by the baseline.

## External-process boundary

`rules.process_policy` declares which layers may construct
`std::process::Command` / `tokio::process::Command`. Boundary violations are
`AA-RS-014`; dynamic program names and unclassifiable sites are `AA-RS-015`
(UNRESOLVED, never guessed, never suppressible). Detection is syntactic:
macros can hide a spawn, and the existing `AA-RS-008` macro markers keep such
files non-clean under `--strict`. See
[contract-reference.md](contract-reference.md#process_policy).

## Reading SARIF output

`check --format sarif` prints one SARIF 2.1.0 document to stdout:

- `version` is always `"2.1.0"`.
- `runs` has exactly one entry. `runs[0].tool.driver.rules` lists the
  `ruleDescriptors` — one descriptor per implemented rule ID
  (`AA-RS-001`, `AA-RS-002`, `AA-RS-003`, `AA-RS-004`, `AA-RS-005`,
  `AA-RS-006`, `AA-RS-008`, `AA-RS-009`, `AA-RS-010`, `AA-RS-011`,
  `AA-RS-012`, `AA-RS-013`, `AA-RS-014`, `AA-RS-015`; generated from the
  canonical `RULE_REGISTRY` in
  `crates/architecture-analyzer/src/diagnostic.rs`), each with `id`,
  `name`, `shortDescription`, `defaultConfiguration.level`, and `helpUri`.
- `runs[0].results` holds one entry per finding, in deterministic order:
  `ruleId`, `level` (`error`/`warning`/`note`), `message.text`, optional
  `locations` (present only when the finding has a source file;
  `artifactLocation.uri` is workspace-relative), and `properties` carrying
  `package`, `module`, `contractRef`, `evidence`, `hint`, and `precision`
  when available.
- A clean check still emits the full document with `"results": []` and
  exit 0.

Rule results reference the rule IDs in the README's rules table; `precision`
is `CONFIRMED` unless the engine says otherwise (`UNRESOLVED` for
`AA-RS-008` gaps, `UNSUPPORTED` for `include!`).

## Proving a refusal is real (negative testing)

Documentation alone never proves enforcement. After wiring the check into a
hook or workflow, verify it refuses a genuine violation:

1. Copy a green workspace (e.g. `examples/quickstart` or
   `tests/fixtures/clean`) to a temp dir.
2. Introduce a real violation — deny an edge the code relies on in the temp
   contract, or add `unsafe { ... }` to a source file whose contract denies
   it.
3. Run `cargo architecture check` (and `--format sarif`) against the temp
   copy with `--manifest-path` / `--contract` pointing at it.
4. Assert exit 1 and the expected `AA-RS-*` ID (`AA-RS-001` for the denied
   edge, `AA-RS-006` for the `unsafe` block).
5. Assert exit 2 for `--strict` on the `unresolved` fixture (analysis gaps
   fail closed).
6. Delete the temp copy.

The integration tests in `crates/cargo-architecture/tests/cli.rs` (the
`sarif_*` cases) implement exactly this pattern — copy them when adding new
enforcement.

## Pre-commit and CI wiring

See [examples/ci-precommit](../examples/ci-precommit/README.md): a
`pre-commit.sh` hook script (blocks commits on exit 1/2) and a `ci-sarif.yml`
workflow snippet (runs the check, validates the SARIF version, uploads the
document). The `strict` job in `.github/workflows/ci.yml` runs the same
positive + negative probes on every push.

For a cross-analyzer gate, emit the common envelope and run the stdlib gate
(see [common-result-contract.md](common-result-contract.md)):

```sh
cargo architecture check --format json-report --head "$GITHUB_SHA" \
  > architecture-envelope.json
python3 tools/analyzer-gate/analyzer_gate.py --config gate.json
```

The gate fails closed on missing/corrupt/unknown-schema envelopes, wrong
tool identity, invalid status, required `ERROR`/`SKIP`, missing or mismatched
HEAD, contract-digest mismatch, coverage over the allowance, duplicate
configuration, exit/outcome inconsistency, and stale head evidence.
