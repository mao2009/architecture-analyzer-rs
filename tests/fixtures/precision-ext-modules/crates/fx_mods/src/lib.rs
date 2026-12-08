//! Precision-ext fixture: module layout + use-tree + alias + re-export + glob.
//! Labels (from code+tests, see tests/precision_ext.rs + docs/limitations.md):
//! nested/inline SUPPORTED, file modules SUPPORTED, use-trees SUPPORTED,
//! scoped alias SUPPORTED, single-hop re-export SUPPORTED,
//! #[path] PARTIALLY (path-attribute marker), internal glob SUPPORTED,
//! external glob UNRESOLVED (glob-import marker).

pub mod inline_outer {
    pub mod inline_inner {
        pub struct ItemA;
        pub mod nested {
            pub struct ItemB;
        }
    }
}

mod filemod;

#[path = "custom.rs"]
mod routed;

pub mod origin {
    pub struct Thing;
}

pub mod reexp {
    pub use crate::origin::Thing;
}

pub mod user {
    use crate::inline_outer::inline_inner::{nested::ItemB, ItemA};
    use crate::reexp::Thing;
    use std::env as env_alias;

    pub fn use_tree() {
        let _ = ItemA;
        let _ = ItemB;
    }

    pub fn via_alias() {
        let _ = env_alias::var("PRECISION_EXT_ALIAS");
    }

    pub fn via_reexport() {
        let _ = Thing;
    }
}

pub mod glob_user {
    use crate::inline_outer::*;

    pub fn touch() -> u32 {
        0
    }
}

pub mod ext_glob_user {
    use std::collections::*;

    pub fn touch() -> u32 {
        0
    }
}
