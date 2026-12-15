//! Strict self-check ext fixture: known-cfg vs complete-analysis.
//! `test`, `target_os`, and `feature` predicates are all "known" (rustc-
//! defined or manifest-declared), yet every gated site stays unresolved:
//! single-target knowledge of any predicate is never all-config proof.
//! `#[cfg_attr(test, allow(..))]` carries no layout effect (no marker);
//! `#[cfg_attr(test, path = ..)]` is layout-affecting (`cfg-gated` +
//! `path-attribute`; the condition is never evaluated).

#[cfg(test)]
pub fn test_only() -> u32 {
    1
}

#[cfg(target_os = "linux")]
pub fn linux_only() -> u32 {
    2
}

#[cfg(feature = "extra")]
pub fn extra_only() -> u32 {
    3
}

#[cfg_attr(test, allow(dead_code))]
pub fn test_linted() -> u32 {
    4
}

#[cfg_attr(test, path = "other_test.rs")]
mod routed;
