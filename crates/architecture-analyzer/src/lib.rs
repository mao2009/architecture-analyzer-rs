//! Static architecture analysis engine for Rust projects.

pub mod cargo_graph;
pub mod contract_diff;
pub mod diagnostic;
pub mod drift;
pub mod output;
pub mod report;
pub mod rules;
pub mod rust_analysis;
pub mod trace;

pub use architecture_contract::sha256;
pub use architecture_contract::Contract;

use std::path::{Component, Path, PathBuf};

/// Make a path absolute (against the process working directory) and resolve
/// `.` / `..` lexically without touching the filesystem. Used so diagnostic
/// `file` fields can be reported relative to the workspace root even when
/// the manifest was passed relatively or contains `..` segments.
/// Lexical only: does not resolve symlinks.
pub fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
