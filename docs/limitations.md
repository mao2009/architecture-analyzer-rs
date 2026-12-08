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

## R3/d precision guarantee scope (revised)

R3/d (issue #19) extends the fail-closed inventory without changing any
established semantic; every item below is a new `UnresolvedUsage` marker
(AA-RS-008, `UNRESOLVED`), never a silent pass and never a new finding type:

- **Re-export chains**: multi-hop `pub use` chains (verified through four
  hops plus an alias hop in `tests/fixtures/precision-chain`) resolve to
  their origin and keep the written path alongside it; banned-API rules see
  through every hop, so indirection is not a ban bypass. Ambiguous targets
  and cycles stay `UNRESOLVED` (`ambiguous-reexport`, `reexport-cycle`).
- **`pub use` glob opacity (`glob-reexport`)**: a name used as `M::Name`
  where `M` contains any `pub use ...::*` (internal or external) may
  invisibly originate from that glob, so the use stays `UNRESOLVED` unless
  a direct re-export edge covers the exact name. The same holds for an
  internal glob-use of a module that itself re-exports.
- **Alias shadowing (`shadowed-alias`)**: call-site paths rewritten through
  a `use ... as ...` alias are still rewritten (fail-closed for bans), but
  when the same module also binds that name with `let`, a parameter, or a
  closure parameter, a marker records that the call may resolve to the
  binding instead. The check is module-granular (bindings are not tracked
  per function body, so a binding in one function flags alias uses in
  sibling functions) and applies to call paths only: type paths resolve
  through the type namespace, which value bindings cannot shadow, and
  `use`-statement evidence lives at module scope where no value binding
  exists.
- **Undeclared externals (`undeclared-external`)**: a `use` whose head
  crate is neither the current crate, `crate`/`self`/`super`,
  `std`/`core`/`alloc`, nor a dependency key from the crate manifest
  (all `[*-dependencies]` tables including table-form headers like
  `[dependencies.my-dep]`, `[target.'cfg(..)'.dependencies.foo]`, and
  `[workspace.dependencies.bar]`, `-` normalized to `_` as Cargo does,
  plus `[workspace.dependencies]` through the nearest `[workspace]`
  ancestor for `foo.workspace = true` inheritance) is unresolvable and
  flagged; the manifest scan is best-effort line-based and an unreadable
  manifest fails closed (empty declared set, so every external `use` gets
  a marker, never silence).
- **Generated code (`build-script`, `include-macro`, `macro-expansion`)**:
  a present `build.rs`, any `include!` invocation, macro definitions, and
  non-benign macro invocations are inventoried as gaps. Macro bodies are
  never expanded, so an `unsafe` item hidden inside `macro_rules!` stays
  invisible to the unsafe rule and the gap marker is what keeps the file
  non-clean.
- **Missing module files (`missing-module-file`)**: a declared non-inline
  `mod` with no discovered file (and no `#[path]` layout override, which
  keeps its own `path-attribute` marker) means cfg-gated file selection
  or a broken layout; the body was not analyzed.

What R3/d still does **not** do (unchanged): full scope-aware name
resolution (shadowing stays approximate, never blocking), proc-macro
expansion, trait-method dispatch, `cfg`/feature-unified resolution, and
conditional-dependency activation beyond the source-side markers above.
Cycle accuracy (`AA-RS-011` member sets, no bystanders) and output
determinism (byte-identical across runs and checkouts) are pinned by
`tests/precision.rs`, the only test file that checks cycles.

Guarantee restated: anything the engine cannot see is reported
(`AA-RS-008`) instead of being treated as clean, and `--strict` turns
every gap above into an error (exit code 2).

## R4/d precision-ext matrix (issue #33; pinned by `tests/precision_ext.rs`)

Honest labels from code + tests; nothing here is a blanket SUPPORTED.
Fixtures live under `tests/fixtures/precision-ext-*/` (temp-copied per run;
determinism is byte-identical across runs and checkouts, like
`tests/precision.rs`).

- **Glob contract patterns**: `*` / `?` / `[...]` / `[!...]` per glob 0.3
  (`{a,b}` is literal, matching is case-sensitive, `*` crosses `::`, `-`
  and `_` fold on both sides, first layer match wins). SUPPORTED with one
  fail-closed gate: a pattern that compiles but can never match (inverted
  range `[z-a]`, likewise `[b-a]`, `[a-Z]`, `[9-0]`, including inside
  `[!...]` and multi-class patterns) is a **load error** (`invalid glob
  pattern`, exit 2), never a silent empty layer; syntax errors were already
  rejected. Ranges at class edges (`[a-]`, `[-a]`) stay valid literals.
- **Modules**: nested + inline modules and use-trees including nested
  groups (`use a::{b, c::{d}}`) are SUPPORTED (proven by AA-RS-002 firing
  through them across a tests-only layer split, not by marker absence).
  Scoped aliases are SUPPORTED (bans fire through the alias); shadowing
  stays PARTIALLY (module-granular `shadowed-alias`, see R3/d section).
  Single-hop `pub use` re-exports are SUPPORTED (written path and resolved
  origin both recorded; the origin edge fires). `#[path]` overrides are
  PARTIALLY (declaration recorded + `path-attribute` marker; the alternate
  layout is not followed, and `cfg_attr(path = ..)` additionally carries
  `cfg-gated` because the condition is not evaluated).
- **Globs in source**: internal `crate::` / `self::` / `super::` globs are
  SUPPORTED (stay internal, no marker, no false layer violation); external
  `*` globs are UNRESOLVED (`glob-import`, `--strict` exit 2).
- **Macros**: benign `format!` / `vec!` / `assert!` / … (fixed list in
  `rust_analysis.rs`) are SUPPORTED (no marker). Non-benign invocations and
  `macro_rules!` definitions are UNRESOLVED (`macro-expansion`; bodies are
  never expanded, so an `unsafe` item hidden in a macro body is invisible
  to the unsafe rule and the marker is what keeps the file non-clean).
  `include!` is UNSUPPORTED (`include-macro` with UNSUPPORTED precision;
  out-of-tree code is never analyzed). A present `build.rs` is UNRESOLVED
  (`build-script`).
- **`cfg`**: PARTIALLY throughout. `#[cfg]`-gated items are flagged
  (`cfg-gated`) but analyzed as written (a ban inside a gated fn still
  fires); gating itself is never resolved. A derive-only
  `#[cfg_attr(.., derive(..))]` is correctly not gating (no marker).
- **Cargo edges**: normal / dev / build kinds, renames, optional flags,
  requested `features`, workspace inheritance (`workspace = true` via the
  nearest `[workspace]` ancestor, incl. table-form headers), and
  proc-macro dependency edges are SUPPORTED (all recorded on the graph;
  dev/build violations report at most as warnings by rule design).
  Target-conditional deps are PARTIALLY (`target_specific` recorded;
  gating itself is not flagged and graph presence is unconditional).
  Proc-macro *expansion* is UNSUPPORTED (call-site `macro-expansion`
  marker); `use proc_macro::...` inside a derive crate is UNRESOLVED
  (`undeclared-external`: the implicit crate is not a manifest key).
