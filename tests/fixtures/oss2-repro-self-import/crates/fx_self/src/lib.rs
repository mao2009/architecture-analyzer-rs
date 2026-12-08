//! Distilled from anyhow (`src/lib.rs:286`): a crate aliasing itself
//! (`pub use anyhow as format_err;`) is a self-import, not a dependency
//! cycle between modules. There is no ordering problem: the edge never
//! leaves the crate.
pub use fx_self as legacy_name;

pub fn value() -> u32 {
    41
}
