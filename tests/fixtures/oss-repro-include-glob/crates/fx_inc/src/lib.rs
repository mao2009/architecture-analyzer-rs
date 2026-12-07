//! Distilled from thiserror: `include!` of build-generated code is out of
//! tree (UNSUPPORTED), and a glob whose head crate differs from the current
//! crate stays UNRESOLVED (fail-closed under `--strict`).

include!("extra_opt.rs");

pub use fx_helper::*;

pub fn run() -> u32 {
    helper() + extra()
}
