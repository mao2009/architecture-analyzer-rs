//! R3/F robustness: adversarial glob patterns through the public contract API.
//!
//! Scope: `Contract::classify_crate` / `classify_module` panic-freedom,
//! fail-closed load rejection of invalid globs, `-`/`_` folding, unicode,
//! case-sensitivity, first-match-wins determinism, and byte-compare
//! determinism. New file only: existing `schema.rs` and inline unit tests
//! are untouched.

use architecture_contract::Contract;

fn contract_with_crate_patterns(patterns: &[&str]) -> Contract {
    let crates = patterns
        .iter()
        .map(|pattern| format!("{pattern:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    Contract::from_json_str(&format!(
        r#"{{
            "schema_version": 1,
            "layers": [{{"name": "app", "crates": [{crates}]}}],
            "rules": {{"unsafe_policy": {{"mode": "warn"}}}},
            "unclassified": {{"mode": "warn"}}
        }}"#
    ))
    .unwrap_or_else(|error| panic!("test patterns must load: {patterns:?}: {error}"))
}

fn matches(pattern: &str, text: &str) -> bool {
    contract_with_crate_patterns(&[pattern])
        .classify_crate(text)
        .is_some()
}

#[test]
fn adversarial_patterns_are_panic_free_with_documented_outcomes() {
    // (pattern, text, expected). Semantics: exact glob first, then a
    // `-`/`_` folded retry; anything invalid never reaches here (rejected
    // at load, see below). `*` crosses `::`; `{a,b}` is literal (glob 0.3
    // has no brace expansion); matching is case-sensitive.
    let cases = [
        ("*", "anything", true),
        ("**", "a::b", true),
        ("?", "x", true),
        ("?", "xy", false),
        ("[abc]", "b", true),
        ("[!abc]", "d", true),
        ("[!abc]", "a", false),
        ("[a-c]", "b", true),
        ("a*b", "axxxb", true),
        ("a*b", "axxxc", false),
        ("exact", "exact", true),
        ("exact", "exact2", false),
        ("exact", "exact::sub", false),
        ("{a,b}", "{a,b}", true),
        ("{a,b}", "a", false),
        ("café-*", "café-core", true),
        ("café-*", "cafe-core", false),
        ("Foo-*", "Foo-x", true),
        ("Foo-*", "foo-x", false),
        ("my-crate", "my_crate", true),
        ("my_crate", "my-crate", true),
        ("shop_*", "shop-core", true),
        ("a/b", "a/b", true),
        ("*suffix", "mid-suffix", true),
        ("prefix-*", "prefix-", true),
        ("*.*", "a.b", true),
        ("*.*", "ab", false),
    ];
    for (pattern, text, expected) in cases {
        assert_eq!(
            matches(pattern, text),
            expected,
            "pattern={pattern:?} text={text:?}"
        );
    }
}

#[test]
fn long_inputs_are_panic_free_and_fast_enough_to_finish() {
    // Adversarial sizes (10k-char name, 500-char pattern, 200 patterns):
    // must terminate with the right answer, never hang or panic. This is a
    // termination guard, not a timing assertion (no wall-clock threshold).
    let long_name = "x".repeat(10_000);
    assert!(matches("*", &long_name));
    assert!(!matches("zzz*", &long_name));
    let segmented = format!("a{}b", "x".repeat(5000));
    assert!(matches("a*b", &segmented));
    let many = (0..200)
        .map(|i| format!("nope-{i:03}-*"))
        .collect::<Vec<_>>();
    let refs = many.iter().map(String::as_str).collect::<Vec<_>>();
    let contract = contract_with_crate_patterns(&refs);
    assert!(contract.classify_crate("zzz-unmatched").is_none());
    assert!(contract
        .classify_crate("nope-042-hit")
        .is_some_and(|layer| layer.name == "app"));
}

#[test]
fn invalid_globs_are_rejected_at_load_fail_closed() {
    // Every pattern here is rejected by `glob::Pattern::new` (glob 0.3):
    // unterminated classes and `***` (bare triple star). A typo'd glob
    // must error loudly, never load as dead config.
    for pattern in ["[", "[a", "[!", "[a-", "***", "a***b"] {
        let text = format!(
            r#"{{
                "schema_version": 1,
                "layers": [{{"name": "app", "crates": [{pattern:?}]}}],
                "rules": {{"unsafe_policy": {{"mode": "warn"}}}},
                "unclassified": {{"mode": "warn"}}
            }}"#
        );
        let error = Contract::from_json_str(&text).unwrap_err().to_string();
        assert!(
            error.contains("invalid glob"),
            "pattern {pattern:?} must fail with an invalid-glob error, got: {error}"
        );
    }
}

#[test]
fn dash_underscore_folding_applies_to_both_sides() {
    // Cargo names are kebab-case, `use` paths snake_case: both spellings
    // classify identically through either pattern spelling.
    for (pattern, text) in [
        ("my-crate", "my_crate"),
        ("my_crate", "my-crate"),
        ("my-crate", "my-crate"),
        ("my_crate", "my_crate"),
    ] {
        assert!(matches(pattern, text), "pattern={pattern:?} text={text:?}");
    }
    assert!(!matches("other-crate", "my_crate"));
}

#[test]
fn first_match_wins_and_is_deterministic() {
    let text = r#"{
        "schema_version": 1,
        "layers": [
            {"name": "first", "crates": ["shop-*"]},
            {"name": "second", "crates": ["shop-core"]},
            {"name": "third", "crates": ["*"]}
        ],
        "rules": {"unsafe_policy": {"mode": "warn"}},
        "unclassified": {"mode": "warn"}
    }"#;
    let contract = Contract::from_json_str(text).unwrap();
    for _ in 0..3 {
        assert_eq!(
            contract
                .classify_crate("shop-core")
                .map(|layer| layer.name.as_str()),
            Some("first")
        );
        assert_eq!(
            contract
                .classify_crate("other")
                .map(|layer| layer.name.as_str()),
            Some("third")
        );
    }
}

#[test]
fn classification_is_deterministic_byte_compare() {
    // Determinism gate: repeated classification over a mixed corpus
    // (unicode, case variants, separators, misses) is byte-identical.
    let contract = contract_with_crate_patterns(&["shop-*", "my_crate", "café-*", "Exact"]);
    let corpus = [
        "shop-core",
        "shop_core",
        "shop-core::api",
        "my-crate",
        "my_crate",
        "café-core",
        "cafe-core",
        "Exact",
        "exact",
        "",
        "unmatched-thing",
        "x",
    ];
    let run = || {
        corpus
            .iter()
            .map(|name| {
                contract
                    .classify_crate(name)
                    .map(|layer| layer.name.clone())
                    .unwrap_or_else(|| "<none>".to_string())
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(run(), run());
}

#[test]
fn module_star_crosses_path_separators_documented() {
    // `*` has no separator concept in glob 0.3, so a module pattern also
    // matches across `::`. Documented (not changed) in this lane: layer
    // authors should anchor module patterns (e.g. `shop_core::api::*`)
    // when they mean "below this module".
    let text = r#"{
        "schema_version": 1,
        "layers": [{"name": "app", "modules": ["shop-*"]}],
        "rules": {"unsafe_policy": {"mode": "warn"}},
        "unclassified": {"mode": "warn"}
    }"#;
    let contract = Contract::from_json_str(text).unwrap();
    assert!(contract.classify_module("shop-core::api").is_some());
}
