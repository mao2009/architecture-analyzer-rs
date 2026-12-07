// Re-export through a local alias: the recorded re-export target must be
// the true origin (`std::env::set_var`), not the stale alias path
// (`osenv::set_var`), so bans and layer attribution see through it.
use std::env as osenv;

pub use osenv::set_var;
