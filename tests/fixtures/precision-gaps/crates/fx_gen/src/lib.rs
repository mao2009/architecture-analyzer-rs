//! Precision fixture: generated-code gaps. `build.rs` output, `include!`
//! contents, macro definitions, and non-benign macro invocations are never
//! analyzed; each must surface as AA-RS-008 (never clean).
//!
//! The `unsafe fn` hidden inside `macro_rules!` is deliberately invisible to
//! the unsafe rule: the `macro-expansion` gap marker is what keeps this file
//! non-clean (fail-closed in strict mode).
include!(concat!(env!("OUT_DIR"), "/generated.rs"));

macro_rules! define_sneaky {
    () => {
        pub unsafe fn sneaky() {}
    };
}

pub fn run() {
    let _ = unexpanded_widget!("precision");
}
