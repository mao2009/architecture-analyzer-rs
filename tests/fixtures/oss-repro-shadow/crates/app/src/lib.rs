//! Member `fx_dup` carries a direct `unsafe` block (AA-RS-006). It shares its
//! lib name with the excluded path package `fx_dup_vendor` it depends on,
//! which shadows it in the lib-name-keyed crate graph (KNOWN BUG: the member
//! is then silently never analyzed).
pub fn f(p: *mut u8) -> u8 {
    unsafe { *p }
}
