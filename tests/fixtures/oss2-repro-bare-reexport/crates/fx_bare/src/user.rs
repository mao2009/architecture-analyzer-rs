//! Consumer importing through the re-exporting parent, as
//! `clap_builder/src/builder/arg.rs` does
//! (`use crate::builder::ArgPredicate;`, `use crate::ArgAction;`, ...).
use crate::mid::Tool;

pub fn build() -> Tool {
    Tool
}
