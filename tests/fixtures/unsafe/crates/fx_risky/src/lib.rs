pub unsafe fn boom() {}

pub fn f() {
    unsafe {
        boom();
    }
}
