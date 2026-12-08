//! Crate with a build script: generated code (if any) is out of tree,
//! so the crate carries a fail-closed marker but stays warning-only
//! outside `--strict`.
pub fn value() -> u32 {
    41
}
