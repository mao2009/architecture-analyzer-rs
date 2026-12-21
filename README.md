# architecture-analyzer-rs

Architecture as Code for Human and AI Developers — static architecture analysis for Rust projects.

This is the Rust port of [mao2009/ArchitectureAnalyzer](https://github.com/mao2009/ArchitectureAnalyzer)
(the C# / Roslyn edition). It enforces a versioned **architecture contract** over your Cargo
workspace: which crates and modules may depend on which, which APIs are banned, how `unsafe`
may be used, and what happens to code that matches no layer.

- Contract as Single Source of Truth (`architecture.contract.json`, schema version 1)
- Stable Rust only; Linux, Windows, macOS
- Deterministic, reproducible diagnostics (human-readable + JSON)
- Fail-closed: unknown config, unknown schema versions, and unanalyzable code are reported —
  never silently treated as clean

Japanese documentation: [README.ja.md](README.ja.md).

## Status (R1)

Implemented and tested: contract loading + validation, Cargo dependency-graph analysis
(normal / dev / build / renamed / optional / target-specific), `syn`-based module/`use`
analysis (inline + file modules, `pub use`, aliases, `crate::`/`self::`/`super::`, visibility),
banned-API detection, unclassified-code policy, external-crate allow/deny lists, `unsafe`
policy, unresolved-analysis tracking with strict fail-closed mode, `init` / `check` / `explain` /
`graph` CLI, JSON Schema + model consistency tests, self-application (dogfooding) to this repo.

Planned (deferred to later phases): per-occurrence exceptions with justification, dependency
cycle detection, baseline files, SARIF output, code generation, deeper semantic analysis
(name resolution through re-exports, macro expansion, `cfg`-gated branches).

See [docs/limitations.md](docs/limitations.md) for what analysis can and cannot prove,
and [docs/rule-mapping.md](docs/rule-mapping.md) for the C# ↔ Rust correspondence.

## Install

Requires Rust 1.89+ (stable).

```sh
cargo install --path crates/cargo-architecture
# then, inside any Cargo workspace:
cargo architecture --help
```

## Quick start

```sh
cd examples/quickstart
cargo architecture check
# Architecture check passed: no violations.

# Break a rule on purpose: add shop_app -> (new shop_db) dependency
# denied by the contract, then re-run to see AA-RS-001/AA-RS-002.
cargo architecture check --format json
cargo architecture explain
cargo architecture graph
```

Or start a contract in your own workspace:

```sh
cargo architecture init     # writes architecture.contract.json
cargo architecture check    # exit 0 clean, 1 violations, 2 config/analysis error
cargo architecture check --strict  # unresolved analysis becomes an error
cargo architecture check --format json-report  # common CI envelope (additive)
cargo architecture check --format json-report --coverage-baseline coverage.json  # ratchet unresolved counts
```

`json-report` keeps the same exit codes but adds an explicit `outcome`,
`coverage`, HEAD evidence, and the contract digest for cross-analyzer CI
gates. See [docs/common-result-contract.md](docs/common-result-contract.md).

## Contract file

`architecture.contract.json` lives next to the workspace `Cargo.toml`:

```jsonc
{
  "schema_version": 1,
  "layers": [
    { "name": "core", "crates": ["shop_core"] },
    { "name": "app", "crates": ["shop_app"], "modules": ["shop_app::web*"] }
  ],
  "rules": {
    "allow": [{ "from": "app", "to": "core" }],
    "deny": [{ "from": "core", "to": "app" }],
    "banned_apis": [{ "path": "std::env::set_var", "reason": "..." }],
    "denied_external_crates": ["openssl"],
    "unsafe_policy": { "mode": "deny" }
  },
  "unclassified": { "mode": "deny" }
}
```

Full reference: [docs/contract-reference.md](docs/contract-reference.md).
Machine-readable schema: [schemas/architecture-contract.schema.json](schemas/architecture-contract.schema.json).

## Rules

| ID | Meaning | Severity |
|---|---|---|
| AA-RS-001 | Disallowed crate dependency (layer allow/deny) | error (warning for dev/build deps) |
| AA-RS-002 | Disallowed module dependency | error |
| AA-RS-003 | Banned API usage (alias-transparent) | error |
| AA-RS-004 | Crate/module matches no layer | per `unclassified.mode` |
| AA-RS-005 | Disallowed external crate | error |
| AA-RS-006 | `unsafe` restricted by policy | per `unsafe_policy.mode` |
| AA-RS-008 | Analysis incomplete (glob import, macro, parse failure) | warning (error under `--strict`) |
| AA-RS-009 | Contract contradiction (allow vs deny, self-deny, dangling layer) | error |
| AA-RS-010 | Dead policy (unused allow rule) | warning (error under `--strict`) |
| AA-RS-011 | Module dependency cycle | error |
| AA-RS-012 | Unused exception (dead exception) | warning (error under `--strict`) |
| AA-RS-013 | Contract tampering (weakened rules) | warning (error under `--strict`) |
| AA-RS-014 | Process spawn outside the allowed boundary | error (`warn` policy mode: warning) |
| AA-RS-015 | Unresolved process spawn (dynamic program or ambiguous constructor) | warning (error under `--strict`) |

Canonical titles, severities, and descriptions live in
`crates/architecture-analyzer/src/diagnostic.rs` (`RULE_REGISTRY`); SARIF
`ruleDescriptors` are generated from that registry. AA-RS-007 is intentionally unassigned.

## Repository layout

```text
crates/architecture-contract  contract model, validation (no workspace deps)
crates/architecture-analyzer   cargo graph + syn analysis + rules + output
crates/cargo-architecture     `cargo architecture` CLI (wiring only, no analysis logic)
schemas/                      JSON Schema for the contract file
tools/analyzer-gate/          common CI gate (Python stdlib) + unit tests
examples/quickstart           minimal runnable sample
tests/fixtures/               synthetic workspaces used by integration tests
docs/                         rule mapping, limitations, references
```

The workspace enforces its own layering on itself (`architecture.contract.json`
at the root): contract ← analyzer ← cli, `unsafe` denied, unclassified denied.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

Contributions: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Support this project

If you find this project useful, you can support its maintenance via [GitHub Sponsors](https://github.com/sponsors/mao2009).

Sponsorship is entirely optional and changes nothing about the license (MIT), the feature set, or support: there are no paid features, no sponsor-only functionality, and no SLA.

## License

MIT — see [LICENSE](LICENSE).
