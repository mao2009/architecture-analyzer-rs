//! Precision fixture: module cycles must be reported accurately (exact
//! member sets, no bystanders) and deterministically (byte-identical across
//! runs and checkouts).

pub mod a {
    use crate::b;

    pub fn ping() -> u32 {
        crate::b::pong()
    }
}

pub mod b {
    use crate::a;

    pub fn pong() -> u32 {
        crate::a::ping()
    }
}

pub mod selfish {
    use crate::selfish;

    pub fn me() -> u32 {
        1
    }
}

pub mod lone {
    pub fn solo() -> u32 {
        3
    }
}
