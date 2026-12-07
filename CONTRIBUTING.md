# Contributing

## Ground rules

- The contract (`architecture.contract.json`) is the Single Source of Truth.
  Code that violates it must change the code, not silently reinterpret the contract.
- Stable Rust only. Linux, Windows, macOS must keep working.
- Never report unanalyzed code as clean: add an `UNRESOLVED` marker and cover it
  with a test asserting the marker (not a false PASS).
- One writer per worktree. Do not edit files owned by another lane; coordinate
  through the Supervisor.
- `main` is protected: no direct commits, no force-push, no history rewrites.
  Land via PR after independent review + required CI.

## Workflow

1. Open or pick an issue. One branch per issue.
2. RED → GREEN: add/adjust a fixture under `tests/fixtures/` plus assertions
   in `crates/*/tests/` before changing behavior.
3. Run the gates:
   ```sh
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   cargo build --workspace --release
   ```
4. Self-check: `cargo run -p cargo-architecture -- check` must stay green.
5. Request independent review (a reviewer agent/session that did not write the change).

## What belongs where

- `architecture-contract`: contract model + validation only. No IO beyond file
  loading, no analysis, no CLI.
- `architecture-analyzer`: graph building, source analysis, rules, output.
- `cargo-architecture`: CLI wiring only. Analysis logic here is a layering
  violation (the workspace's own contract denies `cli -> contract` direct use;
  go through `architecture-analyzer`).

Do not create new crates (`diagnostics`, `baseline`, `validator`, …) until an
independent responsibility with its own public API exists. See the R1 plan for
what was deliberately deferred (exceptions, cycles, baseline, SARIF, codegen).
