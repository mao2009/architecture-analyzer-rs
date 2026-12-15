# R5 investigation: AA-R5-06 strict self-check gate, #29 triage, gate evidence (lane D)

## AA-R5-06 verdict

Strict self-check as a formal CI gate is implementable in minimal form:
add a trusted-contract comparison step (`diff --trusted <base-ref copy>
--candidate <PR copy> --strict`) to the existing `strict` job. It reuses
shipped features only (AA-RS-013 matrix, exit 1/--strict, exit 2/unresolvable),
creates no publish dependency, and needs no trusted-checker infrastructure.

Three checks, three guarantees (do not conflate):

1. **Candidate-built checker self-check** (today's `check` job): catches
   accidents, not adversaries.
2. **Trusted-contract comparison** (the proposed step): catches all
   contract-only weakening; blind to checker subversion.
3. **Independent trusted-checker verification**: absent by design decision
   (no trusted-binary infra); residual risk owned by process (pinned image,
   branch protection, CODEOWNERS).

Co-change limit: checker+contract co-change cannot be fully prevented
in-repo (`tamper-simultaneous` fixture). The analyzer sees neither CI config
nor its own binary. External process controls own the remainder.

Strict self-check on this repo stays red (exit 2, 5× cfg-gated residuals)
until a safety-preserving resolution lands (AA-R5-05, lane A) — never
baselined to pass.

## #29 disposition

| Item | Disposition |
|---|---|
| B F-03 parity test | resolved (`tests/registry_parity.rs`; set equality both directions) |
| B F-04 sarif subset semantics | FOLLOW_UP, optional test-hardening (validity intact) |
| B F-05 3-format identity | FOLLOW_UP, optional (determinism + refusal pins exist) |
| C F1/F2 neutral + wording | resolved (tamper-neutral fixture + docs) |
| D F4+ | FOLLOW_UP pending review-text recovery; code state verified |
| F F1–F6 | done except README label/ja parity + keywords (OPTIONAL, Owner call) |
| A F3 MSRV locked | resolved, keep as-is (`cargo +1.89 check/test --locked` green) |
| E graph features | resolved (human+JSON `features`) |

R5 merges: D-surface ⇒ lane A; #36/#37 ⇒ lane C; tamper semantics ⇒ lane B.
No item expands scope; triage only.

## Enforced vs assumed (CI trust boundary)

Enforced (after the R5 lane merges complete; items marked * land with the
lane indicated): fmt, clippy (`-D warnings`), `cargo test`, release build,
non-strict self-check, fixture strict exits, SARIF violation refusal (*lane B
registry-generated descriptors), harness rustc-script suites (*lane C glue),
trusted-contract diff gate (*lane C glue).

Assumed (not enforced): CODEOWNERS/branch protection prose (files absent;
in-repo), floating stable toolchain (checker built from candidate tree),
independent trusted-checker runs.
