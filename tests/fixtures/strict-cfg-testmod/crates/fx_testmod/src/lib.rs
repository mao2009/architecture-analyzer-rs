//! Strict self-check ext fixture: `#[cfg(test)]` unit-test-module shape.
//! Mirrors the five R5-A self-check residuals. The module gate is flagged
//! (`cfg-gated`) while every dimension inside is still analyzed as written:
//! module declarations (`mod nested` recorded; `mod extra` with no file on
//! disk proves the gated declaration was seen via `missing-module-file`),
//! `use` edges (testscope->app deny fires on both), a banned-API call
//! (AA-RS-003), `unsafe` items (AA-RS-006), and a macro definition +
//! invocation (`macro-expansion`). `#[test]` helpers are not gates.

pub fn run() -> u32 {
    0
}

pub mod helper {
    pub fn ping() -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::run;
    use crate::helper::ping;

    mod nested {
        pub fn nested_fn() -> u32 {
            3
        }
    }

    // Declared but with no file on disk: the declaration itself must be
    // seen (missing-module-file), proving gated `mod` items are analyzed.
    mod extra;

    macro_rules! test_helper {
        () => {
            42
        };
    }

    #[test]
    fn exercises_gated_dimensions() {
        let _ = run();
        let _ = ping();
        let _ = nested::nested_fn();
        std::env::set_var("STRICT_CFG_TESTMOD", "1");
        let _ = unsafe { 1 + test_helper!() };
    }

    #[test]
    fn unsafe_fn_is_recorded() {
        unsafe fn inner() {}
        unsafe {
            inner();
        }
    }
}
