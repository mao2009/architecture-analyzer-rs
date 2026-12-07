//! Distilled from serde_core: mutually exclusive `#[cfg]`-gated
//! `pub use ... as Tool` bindings collide in one scope. Without cfg
//! resolution the target is genuinely ambiguous, so uses stay unresolved
//! (AA-RS-008 `ambiguous-alias`, fail-closed).

#[cfg(unix)]
pub use alpha::Tool as Tool;
#[cfg(windows)]
pub use beta::Tool as Tool;

pub mod alpha {
    pub struct Tool;
}

pub mod beta {
    pub struct Tool;
}

pub fn build() -> Tool {
    Tool
}
