// Same-scope duplicate alias: `tool` binds to two targets.
// Fail-closed: uses of `tool` stay unresolved with an ambiguous-alias
// marker instead of silently resolving to the last writer.
use std::env as tool;
use std::process as tool;

pub fn f() {
    let _ = tool::make();
}
