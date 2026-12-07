#[cfg(feature = "extra")]
pub mod extra;

#[cfg(unix)]
use crate::extra::helper;

pub fn run() -> u32 {
    0
}
