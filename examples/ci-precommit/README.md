# CI + pre-commit example

Minimal wiring that blocks violating changes **before** they land, using only
implemented `cargo architecture` flags. Copy these files into your own
repository and point them at your workspace root.

## Files

- `pre-commit.sh` — Git pre-commit hook. Runs `cargo architecture check`
  (plus a SARIF smoke check) and blocks the commit on exit 1 (violations)
  or exit 2 (config/analysis error). Install with:
  `cp examples/ci-precommit/pre-commit.sh .git/hooks/pre-commit`.
- `ci-sarif.yml` — GitHub Actions workflow snippet. Runs the check, asserts
  the SARIF document is version 2.1.0 with `ruleDescriptors`, and uploads
  it as an artifact (wire it to code scanning if you use it).

## Hook behavior

| Check exit | Hook result |
|---|---|
| 0 (clean, both formats) | Commit proceeds. |
| 1 (violations, proven by the temp-copy probes in `crates/cargo-architecture/tests/cli.rs`) | Commit blocked; findings printed. |
| 2 (bad contract, bad manifest, `--strict` gaps) | Commit blocked; fix config first. |

Fail-closed: if the tool itself errors (missing binary, unreadable
contract), the hook blocks rather than assuming clean.
