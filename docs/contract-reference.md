# Contract reference (schema version 1)

## Top-level fields

| Field | Required | Meaning |
|---|---|---|
| `schema_version` | yes | Integer. R1 accepts `1`. Anything else is a hard error. |
| `layers` | yes | Non-empty. Names must be unique and non-empty. |
| `rules` | no | Defaults to empty allow/deny lists. |
| `unclassified` | no | Defaults to `{"mode": "warn"}`. |

Unknown fields at any level are rejected (fail-closed). `$`-prefixed keys are
**not** special in R1 — they are rejected like any other unknown key.

## Layers

```jsonc
{ "name": "app", "crates": ["shop_app", "web-*"], "modules": ["shop_app::web*"], "description": "..." }
```

- `crates`: glob patterns over crate names. `-` and `_` are equivalent
  (`my-crate` matches `my_crate`) because Cargo package names are kebab-case
  while `use` paths are snake_case.
- `modules`: glob patterns over `crate::module::path` strings.
- Classification: `classify_module` first, then the head crate's layer.
  First matching layer wins. A module whose path matches nothing and whose
  crate matches nothing is **unclassified** (AA-RS-004).

## Rules

### allow / deny

```jsonc
"allow": [{ "from": "app", "to": "core" }],
"deny": [{ "from": "core", "to": "app", "reason": "Why (shown in diagnostics)." }]
```

- Both endpoints must name declared layers.
- `deny` wins over `allow` for the same pair.
- Same-layer references are always allowed.
- Pairs with no rule are **denied** (fail-closed), except same-layer.
- Dev- and build-dependencies violating a rule are reported as warnings
  (they still ship code into tests/build scripts, so they are not ignored).

### banned_apis

```jsonc
"banned_apis": [{ "path": "std::env::set_var", "layers": ["app"], "reason": "..." }]
```

- `path` matches itself and anything below it (`std::process::Command`
  also bans `std::process::Command::new`).
- Empty/absent `layers` means all layers. Scoping is by **use-site layer**:
  the layer containing the reference, not the layer of the banned target
  (external paths classify to nothing, so target-side scoping would never fire).
- Alias-transparent: `use std::env as osenv; osenv::set_var(...)` is still caught.

### External crates

- `denied_external_crates`: always forbidden (e.g. `["openssl"]`).
- `allowed_external_crates`: if present, only listed external crates may be used.
- Workspace members are never "external".

### unsafe_policy

`{"mode": "deny" | "warn" | "allow"}` (default `warn`). Covers `unsafe` blocks,
`unsafe fn`, and `unsafe impl`.

### process_policy

Optional external-process boundary. **Absent means disabled** (no process
analysis at all). It is additive in schema version 1.

```jsonc
"process_policy": {
  "allowed_layers": ["platform"],
  "denied_layers": [],
  "allowed_executables": ["cdrdao", "toc2cue"],
  "mode": "deny"
}
```

- Detection covers `std::process::Command` and `tokio::process::Command`
  constructions: `Command::new(..)`, plain imports
  (`use std::process::Command;`), `use ... as` aliases, and fully-qualified
  paths. Each spawn site is classified by the layer of its **use-site
  module**.
- `denied_layers` wins over `allowed_layers`. A layer in neither list is
  outside the boundary. An **unclassified use site fails closed** as
  `AA-RS-014` (layer `None`): it is never assumed allowed (classify the
  crate/module into an allowed layer to permit it).
- `allowed_executables`, when present, must be non-empty and is checked only
  against a **static string literal** program argument. A dynamic or
  macro-built program name, or a `Command` import bound to more than one
  process origin, is reported as unresolved (`AA-RS-015`); the command name
  and `Command` type are never guessed.
- `mode`: `deny` (default) reports boundary violations as `AA-RS-014` errors;
  `warn` reports them as warnings. `AA-RS-015` is always an `UNRESOLVED`
  marker (error under `--strict`) and is never suppressible by an exception or
  baseline.
- Validation: every listed layer must exist, allow/deny must not overlap,
  `allowed_layers` must be non-empty when the policy is present, and
  executables must be non-empty strings.
- **Syntactic only.** Macros can hide a spawn site; the existing
  macro-expansion `AA-RS-008` markers keep such files non-clean under
  `--strict`. Type aliases (`type C = Command`) are not resolved.


## unclassified

`{"mode": "deny" | "warn" | "allow"}` (default `warn`). `deny` is recommended
once every crate and module is assigned.

## CLI exit codes

- `0` — check passed (warnings allowed).
- `1` — architecture violations found.
- `2` — bad contract, unreadable manifest, or `--strict` analysis gaps.

`check --format json-report --coverage-baseline <file>` compares the live
`coverage` object with a stored one (a bare coverage object or a previous
json-report). New/resolved counts are reported per reason and per layer, and
any increase fails the ratchet with exit 1. The baseline only annotates: it
never suppresses a diagnostic, so it cannot hide an increase.
