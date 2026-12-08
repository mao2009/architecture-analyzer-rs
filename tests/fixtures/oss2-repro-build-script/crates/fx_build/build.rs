//! Minimal build script: presence alone must be fail-closed
//! (AA-RS-008 `build-script`), as on the anyhow trial.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
}
