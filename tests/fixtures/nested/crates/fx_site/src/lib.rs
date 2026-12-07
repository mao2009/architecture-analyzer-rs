pub mod base;

pub mod feature {
    pub mod deep {
        use crate::base::helper;

        pub fn run() -> u32 {
            helper()
        }
    }

    pub mod inline_helper {
        use crate::base::helper;

        pub fn go() -> u32 {
            helper()
        }
    }
}
