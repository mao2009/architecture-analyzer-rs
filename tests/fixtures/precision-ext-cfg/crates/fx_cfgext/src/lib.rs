//! Precision-ext fixture: cfg / cfg_attr handling.
//! Labels (PARTIALLY throughout): gated items are flagged (cfg-gated
//! marker) but still analyzed as written; gating itself is never resolved.
//! A `cfg_attr` carrying `path =` is layout-affecting (cfg-gated +
//! path-attribute markers); a derive-only `cfg_attr` is not gating.

#[cfg(feature = "extra")]
pub fn gated_fn() -> u32 {
    std::env::set_var("PRECISION_EXT_CFG", "1");
    hidden_helper()
}

pub fn hidden_helper() -> u32 {
    7
}

#[cfg(target_os = "linux")]
pub fn linux_only() -> u32 {
    8
}

#[cfg_attr(any(), path = "other.rs")]
mod cfgmod;

#[cfg_attr(feature = "extra", derive(Debug))]
pub struct Plain {
    pub x: u32,
}
