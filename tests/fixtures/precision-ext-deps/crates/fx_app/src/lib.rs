//! Consumer exercising normal / dev / build / target / workspace /
//! proc-macro edges. All edges are recorded by the graph (SUPPORTED as
//! edges); target gating is PARTIALLY modeled (target_specific recorded,
//! gating not flagged); proc-macro expansion itself is UNSUPPORTED.
use fx_derive::dummy;

pub fn run() -> u32 {
    let _ = dummy!();
    fx_lib::helper() + fx_shared::shared_helper()
}
