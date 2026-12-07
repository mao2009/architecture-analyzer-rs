//! Precision fixture: a declared non-inline module with no file on disk.
//! There is no `foo.rs` or `foo/mod.rs` next to this file, so the declared
//! body was never analyzed: the check must stay non-clean with a
//! `missing-module-file` (AA-RS-008) marker, never a silent pass.

mod foo;

pub fn run() -> u32 {
    0
}
