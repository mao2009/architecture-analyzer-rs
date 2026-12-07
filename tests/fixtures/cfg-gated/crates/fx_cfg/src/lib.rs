#[cfg(feature = "extra")]
pub mod extra;

#[cfg(unix)]
use crate::extra::helper;

pub fn run() -> u32 {
    0
}

pub struct Widget {
    #[cfg(feature = "extra")]
    pub gated_field: u32,
    pub plain: u32,
}

impl Widget {
    #[cfg(feature = "extra")]
    pub fn gated_method(&self) -> u32 {
        helper()
    }
}

pub fn run_with_stmt() -> u32 {
    #[cfg(feature = "extra")]
    let value = helper();
    value
}

// A plain `#[cfg_attr(..., derive(..))]` is not gating: no cfg-gated marker.
#[cfg_attr(feature = "extra", derive(Debug))]
pub struct PlainAttr {
    pub plain: u32,
}
