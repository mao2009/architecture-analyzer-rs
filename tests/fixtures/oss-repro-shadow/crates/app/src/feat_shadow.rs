//! Feature-gated divergence: compiled only with `--features shadow-feat`.
//! The `#[cfg]` gate itself is flagged (`cfg-gated`) while the module is
//! still analyzed as written.
pub fn feat_side() -> u32 {
    3
}
