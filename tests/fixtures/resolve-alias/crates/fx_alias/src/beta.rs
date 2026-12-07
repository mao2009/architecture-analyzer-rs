use std::process as tool;

pub fn b() {
    let _ = tool::Command::new("true");
}
