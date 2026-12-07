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

## unclassified

`{"mode": "deny" | "warn" | "allow"}` (default `warn`). `deny` is recommended
once every crate and module is assigned.

## CLI exit codes

- `0` — check passed (warnings allowed).
- `1` — architecture violations found.
- `2` — bad contract, unreadable manifest, or `--strict` analysis gaps.
