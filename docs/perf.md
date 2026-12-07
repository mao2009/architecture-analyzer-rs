# Performance notes (lane R3/F)

Scope: measurement only. No production code was changed in this lane; the
only `src/`-adjacent question was whether `glob_match` in
`crates/architecture-contract/src/lib.rs` deserves a compiled-pattern
cache. Verdict: **no** — measured below.

## Method

- Synthetic load lives in `/tmp/r3bench` (own Cargo project depending on
  `architecture-contract` by path + `glob 0.3`); nothing synthetic is
  committed to this repo.
- Workload: build a contract with `L` layers × `P` glob patterns, classify
  `N` crate names through the real public API
  (`Contract::classify_crate`, which recompiles the `glob::Pattern` on
  every call) vs a scratch precompiled cache with identical match
  semantics (exact match first, then the `-`/`_` folded retry). The cache
  harness still recompiles the folded form per call, so its number is a
  lower bound on what a production cache could save.
- Correctness gate: both paths must agree on every name (`hits` equal).
- Toolchain: rustc 1.100.1, `cargo run --release`.

## Numbers

| Workload | Patterns | Names | Before (current API) | After (scratch cache) | Speedup |
|---|---|---|---|---|---|
| Representative (8 layers × 3) | 24 | 2000 | 22.93 ms | 9.47 ms | 2.42× |
| Adversarial (200 layers × 3) | 600 | 5000 | 1427.65 ms | 610.42 ms | 2.34× |

Per-attempt cost (representative): 2000 names × ≤24 patterns ≈ 48k
match attempts in ~23 ms ⇒ ≈ 0.5 µs per attempt. A realistic workspace
check classifies on the order of hundreds of crates/modules (this repo:
3 crates), i.e. single-digit milliseconds per run — against a pipeline
dominated by `cargo metadata` + `syn` parsing (seconds).

## Decision log

1. **No compiled-pattern cache in `glob_match`.** A ~2.4× micro-speedup on
   classification saves <10 ms on realistic workloads while requiring
   global/locked state or a change to the public `Contract`/`Layer` shape
   (`glob::Pattern` is neither `Serialize` nor cheaply cloneable, and
   `Layer` fields are `pub`, so a memoized table risks staleness after
   mutation). Cost/risk outweighs benefit at real sizes; the adversarial
   workload (600 patterns) is not representative of reviewable contracts.
   Revisit only with a real-world profile showing classification above
   noise, per the no-measurement-free-optimization rule.
2. **No other `src/` change.** The new `r3_*` robustness suites pass
   against current behavior (two RED test-authoring errors during the
   lane — a `ModDeclaration` edge miscount and item-level vs module-level
   imports in the cycle test — were fixed in the tests to match documented
   engine semantics, not in `src/`).
3. **RED notes for future lanes (not changed here, out of scope):**
   `glob::Pattern::new("[z-a]")` compiles yet matches nothing, so a
   validated contract can carry a dead-never-matching pattern that silently
   pushes crates to `unclassified` instead of erroring at load. Flagging
   never-matching classes would touch `Contract::validate` (outside this
   lane's owned region); left for the supervisor.
4. **Determinism preserved (byte-compare):**
   `module_cycle_is_reported_and_output_is_byte_deterministic` runs
   `rules::check` twice over a synthetic workspace and asserts
   `render_json` output is byte-identical; `classification_is_deterministic_byte_compare`
   does the same for `classify_crate` over a unicode/case/separator corpus.
   The release self-check (`cargo run -p cargo-architecture -- check`)
   still exits 2 on this repo's own contract for the known pre-existing
   `json!`/`cfg` markers — unchanged behavior, not silenced.
