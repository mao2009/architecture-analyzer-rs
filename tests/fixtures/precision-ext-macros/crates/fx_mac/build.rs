//! Build script: generated code is out of scope (build-script marker).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
