# Simultaneous contract + checker change (trust boundary)

Attack: weaken the contract AND swap the checker binary (or its flags)
in the same change, so a compromised gate reports clean.

Expectation: the pure `diff_contracts` comparison still classifies the
contract weakening as `Weakening`/`AA-RS-013`. But no in-repo diff can
prove the checker that produced a "clean" verdict was the trusted one.
Full prevention requires external protection (pinned checker version,
immutable CI image, branch protection, CODEOWNERS) -- see
docs/contract-tamper.md appendix. The tool reports; external process owns
the range where checker and target change together. No overclaim.
