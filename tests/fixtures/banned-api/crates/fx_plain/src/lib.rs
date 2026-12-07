/// The `set_var` ban is scoped to the `tool` layer: this crate is in `plain`,
/// so the same call below is intentionally NOT a violation.
pub fn run() {
    std::env::set_var("FX_PLAIN_FLAG", "1");
}
