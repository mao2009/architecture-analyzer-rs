//! Precision fixture: bypass negatives that must stay non-clean.
//!
//! - `top` glob-re-exports `std::env::*`, so any use of `top::<name>` has an
//!   unenumerable origin: `glob-reexport` UNRESOLVED, never silently clean.
//! - `stray` uses `phantom_dep`, which is not `std`, not this crate, and not
//!   in the manifest `[dependencies]` table: `undeclared-external`.

pub mod top {
    pub use std::env::*;
}

pub mod user {
    use crate::top::set_var;

    pub fn go() {
        crate::top::set_var("PRECISION_GLOB", "1");
    }
}

pub mod stray {
    use phantom_dep::gadget;

    pub fn go() {
        gadget();
    }
}

pub mod declared {
    //! Every `use` below names a dependency declared in table form:
    //! `[dependencies.my-dep]`, `[target.'cfg(..)'.dependencies.tdep]`,
    //! and `[workspace.dependencies.wdep]` (inherited with
    //! `workspace = true`). None of them may misfire as
    //! `undeclared-external` (no false positives); only the undeclared
    //! `phantom_dep` above is flagged.
    use my_dep::thing;
    use tdep::other;
    use wdep::ws_item;

    pub fn go() {
        thing();
        other();
        ws_item();
    }
}
