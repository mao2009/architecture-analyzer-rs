//! Distilled from clap_builder: `pub use leaf::Tool;` is the idiomatic
//! bare-relative re-export form (child module by file name). The consumer
//! imports through the re-exporting parent (`use crate::mid::Tool;`), which
//! is an ordinary, fully buildable intra-crate path.
pub mod mid;
pub mod user;
