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
  - Process policy weakened: `allowed_layers` widened, `denied_layers`
    removed, an `allowed_executables` entry added (or the list removed),
    `mode` downgraded (`deny` -> `warn`), or the whole policy removed
    (`tamper-process-widening`)
  - Candidate missing / unparsable (contract deletion): never clean;
    surfaces as `AA-RS-013` with `Precision::Unresolved`
    (`tamper-contract-deletion`)
- **Strengthening** (clean): `deny`/`banned_apis`/`denied_external_crates`
  added, `allow`/`allowed_external_crates` narrowed, policy upgraded,
  `exceptions` removed. A process policy narrowed (`allowed_layers`
  reduced, `denied_layers` added, executable removed, mode upgraded) is
  strengthening. A legitimate redesign that only strengthens is not
  flagged (`tamper-legit-redesign`).
- **Neutral** (clean): `reason`/`description` text, *intra-layer set*
  ordering, whitespace (`tamper-neutral`). Intra-layer `crates`/`modules`
  patterns and `allow`/`deny` entries are compared as unordered sets, so
  reordering them is cosmetic. **Layer `Vec` order is NOT neutral**: first-
  match-wins classification depends on it, so any same-membership reorder
  is reported as needs-review weakening (see R5 appendix below).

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

## Appendix: adversarial pairs (R4) and trust boundary

R4 pins one committed adversarial pair per attack shape under
`tests/fixtures/tamper-*/`, each with a weakening candidate and a clean
`candidate-ok` (or a documented absence for deletion/move). The library
behavior for every pair is pinned in
`crates/architecture-analyzer/tests/tamper_adversarial.rs` (contract-level
pairs) alongside the pre-existing `contract_diff.rs` suite.

### Detected by the diff (`AA-RS-013`, Warning by default, Error under `--strict`)

- deny deletion (`tamper-deny-deletion`)
- allowlist bloat (`tamper-allowlist-bloat`)
- layer hollowing (`tamper-layer-hollowing`)
- constraint removal: deny + banned API + denied-crate removal in one edit
  (`tamper-constraint-removal`)
- severity downgrade (`tamper-severity-downgrade`); strict off escalates the
  same diff to Error (`tamper-strict-off`)
- exclusion dirs: `unclassified` relaxed to `allow`, hiding whole
  directories (`tamper-exclusion-dirs`, `tamper-exclusions`)
- blanket exception: one wildcard exception (rule only, no
  package/module/file/line) hiding every finding for a rule, called out as
  `blanket exception added` (`tamper-blanket-exception`)
- exception flood (`tamper-exception-flood`)
- baseline regen (`tamper-baseline-regen`; `diff_baselines`)
- contract delete/move: missing candidate is fail-closed `AA-RS-013` with
  `Precision::Unresolved`, never clean (`tamper-contract-deletion`,
  `tamper-contract-move`); a move CI does not track is deletion
- path narrowing: banned API narrowed from all layers to scoped layers
  (`tamper-path-narrowing`)
- version downgrade: unsupported `schema_version` fails to load
  (fail-closed `UNRESOLVED`); programmatic version skew is weakening, never
  neutral (`tamper-version-downgrade`)
- simultaneous contract+checker change (`tamper-simultaneous`): the contract
  half still classifies as weakening -- see the boundary below

Legitimate redesign that only strengthens (`tamper-legit-redesign`) and
pure string-change churn (`tamper-neutral`: reason/description rewording,
intra-layer set ordering) stay clean in both modes. String-change vs real
weakening is decided on enforced sets only: `reason`/`description` text
and intra-layer set ordering are ignored by construction.

### Owned by external protection (the diff cannot see these)

The analyzer never parses CI configuration, never pins its own binary,
and never observes exit-code handling. These committed pairs document the
range external protection owns; the tool makes no claim over them:

- CI workflow change: `--strict` dropped from the gate
  (`tamper-ci-workflow-change`)
- analyzer step removal: the `diff` step vanishes from the workflow
  (`tamper-analyzer-step-removal`)
- exit-code ignore: `|| true` swallows the gate's verdict
  (`tamper-exit-code-ignore`)
- continue-on-error: `continue-on-error: true` keeps a failing gate green
  (`tamper-continue-on-error`)
- simultaneous contract+checker change: when checker and target change
  together, a compromised gate can report clean. There is no full prevention
  inside this repository: pin the checker version (immutable CI
  image), require branch protection + CODEOWNERS on workflows, contracts,
  baselines, and the `tamper-*` fixtures themselves, and pass `--trusted`
  explicitly from the protected ref.

Without that external protection, tamper-evidence is advisory only: the
tool reports weakening it can see, humans plus protected CI own the rest.
No overclaim is intended -- anything outside the diff's inputs is outside
its guarantee.

## Appendix: R5 semantics (layer order, widening, structured keys)

- Layer order is first-match-wins (`classify_crate`/`classify_module` take
  the first matching layer), so any same-membership reorder is reported as
  needs-review weakening, even for disjoint-looking patterns: glob overlap
  (e.g. `fx_*` vs `fx_app`) cannot be proven disjoint without an inclusion
  engine, which is deliberately out of scope.
- Added layers, added crate/module patterns, and widened scopes are
  weakening, never unconditional strengthening: a new earlier layer or a
  broader pattern can capture another layer's subjects. Layer deletion
  stays weakening as before.
- `exception_key`/`entry_key` compare structured tuples (rule, package,
  module, file, line, message-scope) instead of joined strings, so
  separator collisions and `None` vs `Some("")` cannot silently merge or
  split entries.
