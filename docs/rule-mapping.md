# C# ↔ Rust rule mapping

Source: `mao2009/ArchitectureAnalyzer` @ `150d5b1` (v0.2.1, schema v1–v5) and this
repository (contract schema version 1).

C# diagnostic IDs use the `AARC` prefix; Rust IDs use `AA-RS` so findings from the
two implementations are never confused.

| C# (AARC) | Rust (AA-RS) | Relationship |
|---|---|---|
| AARC001 contract load | config/parse errors, exit code 2 | PORT (fail-closed; unknown keys rejected in both) |
| AARC002 forbidden dependency | AA-RS-001 crate dep, AA-RS-002 module dep | ADAPT (`namespaceRoots` → `crates`/`modules` globs; allow+deny edges) |
| AARC003 forbidden API | AA-RS-003 banned API | ADAPT (C# is per-layer `{layer, type, member}`; Rust bans are global or per-layer via `layers`) |
| AARC004/005/006 layer declaration | — | NOT_APPLICABLE (C# marker-attribute system has no Rust equivalent in R1) |
| AARC007 interop boundary | — | NOT_APPLICABLE (C# P/Invoke concept) |
| AARC008/009 config value/key | unknown key → error; invalid value → error | ADAPT (stricter: C# warns, Rust fails) |
| AARC010 unclassified type | AA-RS-004 unclassified crate/module | PORT (`ignore`→`allow` naming; both default permissive, both support deny) |
| AARC011 dependency cycle | — | DEFER (Cargo forbids crate cycles; module-cycle detection is a later phase) |
| AARC012 baseline load | — | DEFER (no baseline file in R1) |
| AARC013 baseline capture | — | DEFER |
| (explicitly no coverage) | AA-RS-006 unsafe policy | EXTEND (C# documents no `unsafe` coverage; Rust adds deny/warn/allow) |
| (explicitly no coverage) | AA-RS-005 external crates | EXTEND (allow/deny lists for third-party crates) |
| operational config | AA-RS-008 unresolved analysis | ADAPT (C# generated-code skipping → Rust macro/`include!`/glob tracking + `--strict` fail-closed) |
| (no C# equivalent) | AA-RS-014 process boundary, AA-RS-015 unresolved process | EXTEND (declarative external-process boundary over `std`/`tokio` `Command`; C# has no process policy) |
| `schemaVersion` 1–5 (int, optional) | `schema_version: 1` (int, required) | ADAPT (same concept, integer versioning kept; `snake_case` per Rust convention) |
| `exceptions[]` (v5) | — | DEFER (requires justification review workflow) |

## Deliberate differences

- **Contract filename**: C# uses `architecture.contract.json` wired via MSBuild `AdditionalFiles`;
  Rust uses the same filename, resolved next to the workspace manifest (or via `--contract`).
- **CLI**: C# has no analysis CLI (Roslyn in-build) plus a baseline-generator dotnet tool.
  Rust ships `cargo architecture {init,check,explain,graph}` with exit codes 0/1/2.
- **Layer model**: C# classifies by namespace prefix + optional marker attributes.
  Rust classifies by crate-name globs and `crate::module::path` globs (first match wins).
- **No per-compilation model**: C# analyzes per Roslyn compilation; Rust analyzes the whole
  workspace at once (transitive closure available via `graph`).
