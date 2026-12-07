//! Build script: its generated code (`OUT_DIR`) is out of scope for the
//! analyzer and must be inventoried as a gap, never silently ignored.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
