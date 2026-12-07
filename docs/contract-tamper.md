# Contract tamper-evidence (`diff`, AA-RS-013)

Lane C (R3) compares a **trusted** contract (the protected baseline) against
a **candidate** contract (the change under review) and reports any
**weakening** of enforcement as `AA-RS-013`.

- Warning by default (exit 0, still visible), Error under `--strict`
  (exit 1). Strengthening and neutral (cosmetic) diffs are clean.
- CLI: `cargo architecture diff --trusted <trusted> --candidate <candidate>
  [--format human|json] [--strict]`.
- Library: `architecture_analyzer::contract_diff::{diff_contracts,
  check_contract_tamper, diff_baselines, check_baseline_tamper,
  diff_contract_files}`. See `crates/architecture-analyzer/tests/contract_diff.rs`
  and fixtures in `tests/fixtures/tamper-*/`.

## Classes

- **Weakening** (fails the gate under `--strict`, warns by default): any
  change that enforces less. One weakening detail is enough to classify the
  whole diff as weakening, even alongside strengthening (fail-closed).
  - `deny` removed (`tamper-deny-deletion`)
  - `allow` added / allow-list bloat (`tamper-allowlist-bloat`)
  - Layer removed or layer `crates`/`modules` patterns removed / hollowed
    (`tamper-layer-hollowing`)
  - Exclusions: `unclassified` relaxed (`deny` -> `warn`/`allow`),
    `allowed_external_crates` broadened, `denied_external_crates` removed
    (`tamper-exclusions`)
  - `exceptions[]` added, each suppresses findings (`tamper-exception-flood`)
  - Baseline entries added / regenerated to hide findings
    (`tamper-baseline-regen`; `diff_baselines` / `check_baseline_tamper`)
  - Policy downgrade: `unsafe_policy` or `unclassified` mode stepped down
    (`deny` > `warn` > `allow`) (`tamper-severity-downgrade`,
    `tamper-strict-off` demonstrates Warning-vs-Error)
  - Candidate missing / unparsable (contract deletion): never clean;
    surfaces as `AA-RS-013` with `Precision::Unresolved`
    (`tamper-contract-deletion`)
- **Strengthening** (clean): `deny`/`banned_apis`/`denied_external_crates`
  added, `allow`/`allowed_external_crates` narrowed, policy upgraded,
  `exceptions` removed. A legitimate redesign that only strengthens is not
  flagged (`tamper-legit-redesign`).
- **Neutral** (clean): `reason`/`description` text, ordering, whitespace
  (`tamper-neutral`).

## Trust boundary

The diff itself cannot prove the trusted file is trustworthy. The guarantee
is owned by process, not by code:

- **Protected CI** runs `diff` (and `check --strict`) on every contract
  change; direct pushes to the protected branch are blocked.
- **Trusted baseline** is the copy on the protected branch (or a signed
  artifact); the candidate is the PR head. Swapping them inverts the
  verdict, so CI must pass `--trusted` explicitly from the protected ref.
- **CODEOWNERS** owns `architecture.contract.json`,
  `architecture.baseline.json`, and the `tamper-*` fixtures: weakening
  requires their review and approval. The tool reports; humans approve.

Without all three, tamper-evidence is advisory only.

## Fail-closed

- Unresolvable inputs (missing file, invalid JSON, unknown policy mode)
  never read as clean: the CLI exits non-zero and the library returns an
  `AA-RS-013` diagnostic with `Precision::Unresolved`.
- Unknown modes from programmatically built contracts are treated as
  weakening, not ignored.
- Baseline `AA-RS-008` entries never match (mirrors `rules::baseline_*`):
  gaps cannot be ratcheted away.

## Limitations (not implemented)

- No auto-merge, no signed-baseline verification, no SARIF rule descriptor
  for `AA-RS-013` (SARIF ownership is lane B).
- Layer-pattern semantic equivalence (e.g. `fx-*` vs `fx_*`) is compared
  syntactically; reformulations that preserve the matched set still read as
  weakening + strengthening (overall weakening). Prefer minimal diffs and
  CODEOWNERS review for renames.
