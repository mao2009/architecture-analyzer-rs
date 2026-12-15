//! Default-layout file for the `#[cfg_attr(test, path = ...)]` module
//! declaration in `lib.rs`. The declaration is layout-overridden
//! (`path-attribute`) and gated (`cfg-gated`); the file itself is plain.

pub fn routed_fn() -> u32 {
    5
}
