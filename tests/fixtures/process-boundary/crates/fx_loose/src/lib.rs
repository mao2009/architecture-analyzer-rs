//! Unclassified crate (unclassified.mode = allow): a spawn site still
//! fails closed because it cannot be attributed to an allowed layer.

pub fn run() {
    let _ = std::process::Command::new("cdrdao").output();
}
