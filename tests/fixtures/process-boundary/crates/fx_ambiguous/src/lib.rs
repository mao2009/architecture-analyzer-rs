//! Two `Command` origins are visible in one scope: the constructor is
//! ambiguous and must be reported unresolved, never guessed or dropped.

use std::process::Command;

pub fn run() {
    use tokio::process::Command;
    // Valid Rust: the function-scoped import shadows the crate-root one.
    let _ = Command::new("rm").output();
}
