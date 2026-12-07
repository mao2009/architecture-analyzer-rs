//! Distilled from itoa: `macro_rules!` bodies are token soup to `syn`, so
//! dependencies (including `unsafe`) hidden inside them are invisible; only
//! the definition and expansion sites are flagged fail-closed (AA-RS-008).

/// Directly written `unsafe`: CONFIRMED finding (AA-RS-006).
pub fn direct(ptr: *mut u8) -> u8 {
    unsafe { *ptr }
}

/// Everything inside a `macro_rules!` definition is unexpanded.
macro_rules! define_hidden {
    () => {
        pub fn hidden(ptr: *mut u8) -> u8 {
            unsafe { *ptr }
        }
    };
}

define_hidden!();

/// Feature-gated import: analyzed as written, gating unresolved (AA-RS-008).
#[cfg(feature = "never")]
pub use core::marker::PhantomData as GatedMarker;

pub fn value() -> u32 {
    41
}
