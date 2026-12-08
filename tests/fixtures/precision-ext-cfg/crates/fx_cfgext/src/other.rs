//! Alternate layout target named by the `cfg_attr(path = ...)` override.
//! The analyzer does not evaluate the condition (PARTIALLY): the declared
//! module keeps its default-layout marker regardless of which file wins.
pub fn other_fn() -> u32 {
    10
}
