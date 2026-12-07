# Analysis scope and limitations

This tool proves the presence of violations it reports. It does **not** prove the
absence of violations it cannot see. Anything it cannot analyze is reported
(AA-RS-008) instead of being treated as clean, and `--strict` turns those gaps
into errors (exit code 2).

## Precision levels

Every finding carries a precision:

- `CONFIRMED` — established by syntax + manifest evidence (e.g. a direct `use` path).
- `POTENTIAL` — reserved for future heuristics. R1 does not emit it.
- `UNRESOLVED` — the construct was seen but its targets are not fully known
  (glob imports from external crates, unexpanded macros). Fail-closed under `--strict`.
- `UNSUPPORTED` — reserved for constructs the engine deliberately does not model
  (e.g. `include!` contents are out-of-tree code). Reported, never ignored.

## What R1 resolves

- `mod` / `use` / `pub use`, inline and file modules, `mod.rs`, `#[path]` (flagged).
- `crate::`, `self::`, `super::` prefixes, aliases (`use x as y`, applied textually),
  use-trees (nested groups included).
- Function calls and type paths as API evidence; comments and string literals are
  never parsed as code (analysis is `syn`-driven, not regex-driven).
- Cargo edges: normal / dev / build, renames, optional, target-specific, with
  direct vs transitive distinction in `graph` output.
- `unsafe` blocks, `unsafe fn`, `unsafe impl`; visibility is parsed.
- Within-crate globs (`super::*`, `self::*`, `crate::*`) stay internal by construction.

## What R1 does not resolve

- Name resolution across re-exports (attribution is by the written path's head crate).
- Aliases (`use x as y`) are applied crate-globally and textually, without
  scope sensitivity: a local binding shadowing an alias can produce a
  fail-closed false positive. Recorded per `ApiUsage.from_module`; scope-aware
  resolution is future work.
- Glob imports from **external** crates (`use serde::*` → AA-RS-008, not silently clean).
- Trait method dispatch targets.
- Macro expansion and proc macros (except a benign list: `format!`, `assert!`, …).
  `serde_json::json!` contents, for example, are reported as unanalyzed.
- `include!` and build.rs-generated code.
- `cfg` / Cargo-feature-gated branches (all branches are analyzed as written;
  feature-unification effects are not modeled).
- Conditional dependency activation beyond recording `target_specific`:
  manifest `[target.cfg(..)]` dependencies are recorded as edges but are not
  flagged (gating the dependency itself is out of scope; only `#[cfg]` /
  layout-affecting `#[cfg_attr]` gates in Rust source emit AA-RS-008).

## Strict mode

`cargo architecture check --strict` upgrades every AA-RS-008 to an error and exits 2.
Use it in CI when any unanalyzed code must block the gate. Default mode warns so
that adoption does not require a macro-free codebase on day one.

## Non-goals carried over from the C# edition

Like its C# counterpart, this tool does not claim reflection/`dynamic` coverage
(Rust equivalent: dynamic dispatch boundaries above), does not analyze excluded
generated code, and treats unclassified code per explicit policy rather than by
silent default.
