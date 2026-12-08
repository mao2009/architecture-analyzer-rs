//! Member `fx_dup` carries a direct `unsafe` block (AA-RS-006). It shares its
//! lib name with the excluded path package `fx_dup_vendor` it depends on.
//!
//! R4 lane A extensions (same fixture, still offline and lockfile-free):
//! - same-name module `fx_dup::shared` exists on both sides (member
//!   `src/shared.rs`, vendor `src/shared.rs`);
//! - dep alias (source-level): the shadowed lib is also imported as
//!   `shadow_helper` (`use ... as ...`);
//! - feature/cfg divergence: `feat_shadow` is `#[cfg(feature = "shadow-feat")]`
//!   (member only), so its gate marker appears regardless of features;
//! - multi-workspace: `vendor/fx_dup` carries its own `[workspace]`, yet the
//!   parent workspace still resolves it as a path dependency with the same
//!   lib name (the shadowing case).
pub mod shared;
#[cfg(feature = "shadow-feat")]
pub mod feat_shadow;

// Dep-alias use of the shadowed lib under a local alias name.
use fx_dup::helper as shadow_helper;

pub fn f(p: *mut u8) -> u8 {
    unsafe { *p }
}

pub fn g() -> u32 {
    shadow_helper()
}
