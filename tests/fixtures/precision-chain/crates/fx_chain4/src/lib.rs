//! Precision fixture: a banned API reached through a four-hop `pub use`
//! chain plus one alias hop. The analyzer must resolve every hop and still
//! report the ban (indirection is never a clean bypass).

pub mod origin {
    pub use std::env::set_var;
}

pub mod l1 {
    pub use crate::origin::set_var;
}

pub mod l2 {
    pub use crate::l1::set_var;
}

pub mod l3 {
    pub use crate::l2::set_var;
}

pub mod user {
    use crate::l3::set_var;
    use crate::l2::set_var as trigger;

    pub fn go() {
        set_var("PRECISION_CHAIN", "1");
    }

    pub fn go_alias() {
        trigger("PRECISION_CHAIN_ALIAS", "1");
    }
}
