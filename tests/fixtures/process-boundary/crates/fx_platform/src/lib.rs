//! Backend layer: the only layer allowed to spawn external processes.

pub fn run() {
    // Direct, allowed executable.
    let _ = std::process::Command::new("cdrdao").arg("read-cd").output();
    // Module alias.
    use std::process as p;
    let _ = p::Command::new("toc2cue").output();
    // Fully-qualified path.
    let _ = ::std::process::Command::new("cdrdao").output();
    // Type alias for Command itself.
    use std::process::Command as Cmd;
    let _ = Cmd::new("cdrdao").output();
}
