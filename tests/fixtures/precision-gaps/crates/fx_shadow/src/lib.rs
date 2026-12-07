//! Precision fixture: a local binding shadows an alias name. The engine is
//! scope-approximate (module granularity): it keeps the alias rewrite
//! (fail-closed for bans) AND emits a `shadowed-alias` gap marker so the
//! possible misattribution is never silent.
use std::env as osenv;

pub fn run() {
    // Banned through the alias; still caught (fail-closed).
    osenv::set_var("PRECISION_SHADOW", "1");
}

pub fn other(osenv: &str) -> &str {
    // A value binding with the alias name exists in this module, so uses
    // through `osenv` may resolve to the binding instead (approximate).
    osenv
}
