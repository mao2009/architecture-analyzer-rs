//! Precision-ext fixture: macro + include! inventory.
//! Labels: benign macros SUPPORTED (no marker), non-benign macro call +
//! macro definition UNRESOLVED (macro-expansion), include! UNSUPPORTED
//! (include-macro), build.rs UNRESOLVED (build-script). The `unsafe fn`
//! hidden inside `macro_rules!` stays invisible to the unsafe rule: the
//! gap marker is what keeps the file non-clean (never a silent unsafe pass).

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

macro_rules! define_sneaky {
    () => {
        pub unsafe fn sneaky() {}
    };
}

pub fn run() {
    // Benign (SUPPORTED): provably no module dependencies, no markers.
    let _ = format!("{}{}", 1, 2);
    let _ = vec![1, 2, 3];
    assert!(true);
    // Non-benign (UNRESOLVED): never expanded, always a marker.
    let _ = unexpanded_widget!("precision-ext");
}
