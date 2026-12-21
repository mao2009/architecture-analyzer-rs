//! Spawn site inside the allowed layer with a dynamic program name: only
//! AA-RS-015 (unresolved), no boundary violation.

pub fn run(program: &str) {
    let _ = std::process::Command::new(program).output();
}
