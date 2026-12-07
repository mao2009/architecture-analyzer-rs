use std::env as osenv;

pub fn run() {
    // Banned via alias: `osenv` resolves to `std::env`.
    osenv::set_var("FX_TOOL_FLAG", "1");
    // Banned directly: spawning subprocesses is forbidden here.
    let _ = std::process::Command::new("true").output();
}
