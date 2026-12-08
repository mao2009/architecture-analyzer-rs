# Contract move attack (fail-closed)

Attack: rename `architecture.contract.json` (e.g. to `arch/contract.json`)
without updating CI, so the checker loads a fallback/default contract or
fails open on the missing path.

Expectation: `diff_contract_files` with the candidate missing at the
protected path reports `AA-RS-013` with `Precision::Unresolved` (never
clean). A move that CI does not track is indistinguishable from deletion,
and is treated as deletion. Protected CI must pin the contract path and
fail the gate when it is absent.
