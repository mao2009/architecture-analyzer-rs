//! Lane B (R2): scoped aliases, multi-hop `pub use` tracking, external-glob
//! fail-closed behavior, and ambiguity markers.
//!
//! These tests drive `analyze_crate_sources` directly over committed
//! fixtures under `<repo>/tests/fixtures/resolve-*`. They assert
//! fail-closed resolution: unanalyzable or ambiguous names stay
//! `UNRESOLVED`, never silently clean.

use std::path::{Path, PathBuf};

use architecture_analyzer::diagnostic::Precision;
use architecture_analyzer::rust_analysis::analyze_crate_sources;

fn workspace_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn analyze_fixture_crate(
    fixture: &str,
    crate_dir_rel: &str,
    crate_name: &str,
) -> architecture_analyzer::rust_analysis::SourceAnalysis {
    let crate_dir = workspace_fixture(fixture).join(crate_dir_rel);
    analyze_crate_sources(crate_name, &crate_dir).unwrap_or_else(|error| {
        panic!("fixture {fixture}/{crate_dir_rel}: analysis failed: {error}")
    })
}

#[test]
fn scoped_aliases_do_not_leak_across_modules() {
    let analysis = analyze_fixture_crate("resolve-alias", "crates/fx_alias", "fx_alias");
    let paths: Vec<(&str, &str)> = analysis
        .api_usages
        .iter()
        .map(|usage| (usage.from_module.as_str(), usage.path.as_str()))
        .collect();

    // `alpha::tool` is `std::env`, `beta::tool` is `std::process`.
    assert!(
        paths.contains(&("fx_alias::alpha", "std::env::var")),
        "alpha alias must resolve to std::env (scoped), got: {paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|(from, path)| *from == "fx_alias::beta"
                && path.starts_with("std::process::Command")),
        "beta alias must resolve to std::process (scoped), got: {paths:?}"
    );
    // `gamma` never imports `tool`: the bare name must NOT be rewritten
    // through another module's alias (no cross-module leakage).
    assert!(
        paths.contains(&("fx_alias::gamma", "tool::var")),
        "unimported `tool` in gamma must stay unresolved, got: {paths:?}"
    );
}

#[test]
fn multi_hop_pub_use_resolves_to_origin() {
    let analysis = analyze_fixture_crate("resolve-reexport", "crates/fx_chain", "fx_chain");
    // `user` writes `crate::top::Thing`; `top` re-exports `mid`, `mid`
    // re-exports `base`. The resolved origin must be recorded in addition
    // to the written path (attribution preserved, resolution added).
    assert!(
        analysis.module_dependencies.iter().any(|dep| {
            dep.from_module == "fx_chain::user" && dep.to_module == "fx_chain::top::Thing"
        }),
        "written path preserved, got: {:?}",
        analysis.module_dependencies
    );
    assert!(
        analysis.module_dependencies.iter().any(|dep| {
            dep.from_module == "fx_chain::user" && dep.to_module == "fx_chain::base::Thing"
        }),
        "multi-hop re-export must resolve to origin, got: {:?}",
        analysis.module_dependencies
    );
}

#[test]
fn ambiguous_reexport_is_marked_unresolved() {
    let analysis = analyze_fixture_crate("resolve-ambiguous", "crates/fx_ambig", "fx_ambig");
    // `mixed::Thing` is re-exported from both `a` and `b`: ambiguous.
    assert!(
        analysis
            .unresolved
            .iter()
            .any(|item| item.reason == "ambiguous-reexport"),
        "ambiguous re-export must emit a marker, got: {:?}",
        analysis.unresolved
    );
    // Fail-closed: the ambiguous `use crate::mixed::Thing` must not be
    // recorded as CONFIRMED.
    let user_deps: Vec<_> = analysis
        .module_dependencies
        .iter()
        .filter(|dep| dep.from_module == "fx_ambig::user")
        .collect();
    assert!(
        user_deps
            .iter()
            .all(|dep| dep.precision == Precision::Unresolved),
        "ambiguous use must stay UNRESOLVED, got: {user_deps:?}"
    );
}

#[test]
fn reexport_cycle_terminates_with_marker() {
    let analysis = analyze_fixture_crate("resolve-ambiguous", "crates/fx_ambig", "fx_ambig");
    assert!(
        analysis
            .unresolved
            .iter()
            .any(|item| item.reason == "reexport-cycle"),
        "re-export cycle must emit a marker (visited-set guard), got: {:?}",
        analysis.unresolved
    );
}

#[test]
fn external_glob_stays_unresolved() {
    let analysis = analyze_fixture_crate("resolve-ambiguous", "crates/fx_ambig", "fx_ambig");
    let ext_deps: Vec<_> = analysis
        .module_dependencies
        .iter()
        .filter(|dep| dep.from_module == "fx_ambig::ext")
        .collect();
    assert!(!ext_deps.is_empty(), "expected ext glob dependency");
    assert!(
        ext_deps
            .iter()
            .all(|dep| dep.precision == Precision::Unresolved),
        "external glob must stay UNRESOLVED, got: {ext_deps:?}"
    );
    assert!(
        analysis
            .unresolved
            .iter()
            .any(|item| item.reason == "glob-import"),
        "external glob must keep its glob-import marker, got: {:?}",
        analysis.unresolved
    );
}
