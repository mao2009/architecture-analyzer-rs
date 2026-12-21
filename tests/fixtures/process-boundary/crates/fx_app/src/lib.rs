//! Application layer: must not spawn external processes.

pub fn run(program: &str) {
    // Static executable, but this layer is outside the boundary.
    let _ = std::process::Command::new("rm").output();
    // Alias must still be attributed to this layer.
    use std::process as p;
    let _ = p::Command::new("rm").output();
    // Dynamic program name: never guessed.
    let _ = std::process::Command::new(program).output();
}
