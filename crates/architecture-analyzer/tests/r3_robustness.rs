//! R3/F robustness: deep nesting, huge use-trees, adversarial snippets,
//! and FS/symlink/unicode/CRLF/cycle-graph checks via NEW tests only.
//!
//! All workspaces live under `std::env::temp_dir` (synthetic load, never
//! committed). Drives the real `analyze_crate_sources` + `rules::check`
//! pipeline with std only (no new dev-dependencies). Fail-closed: gaps
//! surface as `UNRESOLVED` markers or `Err`, never as a clean pass, and
//! nothing here may panic.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use architecture_analyzer::rust_analysis::analyze_crate_sources;
use architecture_contract::Contract;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("arch-r3f-{}-{}-{}", std::process::id(), tag, id));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("scratch dir is removable");
    }
    std::fs::create_dir_all(dir.join("src")).expect("scratch src dir is creatable");
    dir
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent dir is creatable");
    }
    std::fs::write(path, content).expect("test file is writable");
}

fn contract_for(crate_pattern: &str) -> Contract {
    Contract::from_json_str(&format!(
        r#"{{
            "schema_version": 1,
            "layers": [{{"name": "app", "crates": [{crate_pattern:?}]}}],
            "rules": {{"unsafe_policy": {{"mode": "warn"}}}},
            "unclassified": {{"mode": "warn"}}
        }}"#
    ))
    .expect("test contract loads")
}

#[test]
fn deep_inline_nesting_is_panic_free() {
    // 48 levels of inline `mod` nesting in one file: attribution must stay
    // on the leaf module, with no stack overflow or panic.
    let dir = unique_temp_dir("deep-inline");
    let depth = 48;
    let mut src = String::from("pub fn root() {}\n");
    for level in 0..depth {
        src.push_str(&format!("pub mod l{level:02} {{\n"));
    }
    src.push_str("pub fn leaf() { std::process::exit(0); }\n");
    for _ in 0..depth {
        src.push_str("}\n");
    }
    write_file(&dir.join("src/lib.rs"), &src);

    let analysis = analyze_crate_sources("r3deep", &dir).expect("analysis succeeds");
    let leaf: String = (0..depth)
        .map(|level| format!("l{level:02}"))
        .fold("r3deep".to_string(), |acc, seg| format!("{acc}::{seg}"));
    assert!(
        analysis.modules.iter().any(|module| module.path == leaf),
        "leaf module must be discovered, got: {:?}",
        analysis.modules.iter().map(|m| &m.path).collect::<Vec<_>>()
    );
    assert!(
        analysis
            .api_usages
            .iter()
            .any(|usage| usage.from_module == leaf),
        "call inside the leaf must attribute to the leaf module"
    );
}

#[test]
fn wide_module_tree_is_panic_free() {
    // 300 sibling inline modules, each with a distinct `use`: every
    // dependency is recorded, none dropped, no panic.
    let dir = unique_temp_dir("wide");
    let count = 300;
    let mut src = String::new();
    for i in 0..count {
        src.push_str(&format!("pub mod w{i:03} {{\nuse std::fmt;\n}}\n"));
    }
    write_file(&dir.join("src/lib.rs"), &src);

    let analysis = analyze_crate_sources("r3wide", &dir).expect("analysis succeeds");
    assert_eq!(analysis.modules.len(), count + 1, "crate root + siblings");
    assert_eq!(analysis.module_dependencies.len(), count * 2);
}

#[test]
fn huge_use_tree_is_panic_free() {
    // One `use` group with 1500 entries plus matching declarations: the
    // collector is iterative over group items, so this must complete with
    // exactly one dependency per entry.
    let dir = unique_temp_dir("huge-use");
    let count = 1500;
    let mut src = String::new();
    for i in 0..count {
        src.push_str(&format!("pub mod m{i:04} {{}}\n"));
    }
    let names = (0..count)
        .map(|i| format!("m{i:04}"))
        .collect::<Vec<_>>()
        .join(", ");
    src.push_str(&format!("pub use crate::{{{names}}};\n"));
    write_file(&dir.join("src/lib.rs"), &src);

    let analysis = analyze_crate_sources("r3huge", &dir).expect("analysis succeeds");
    // `pub mod mN {}` declarations also emit containment edges; count only
    // the `pub use` edges (one per group entry).
    let use_deps = analysis
        .module_dependencies
        .iter()
        .filter(|dep| {
            dep.from_module == "r3huge"
                && dep.to_module.starts_with("r3huge::m")
                && dep.kind != architecture_analyzer::rust_analysis::ModuleDepKind::ModDeclaration
        })
        .count();
    assert_eq!(use_deps, count, "one dependency per use-group entry");
}

#[test]
fn adversarial_snippet_corpus_is_panic_free() {
    // Each snippet is a crate `lib.rs` analyzed in isolation. None may
    // panic; failure modes are `Ok` + markers or `Err` (fail-closed).
    let snippets: &[(&str, &str)] = &[
        ("empty", ""),
        ("whitespace", "   \n\t\n"),
        ("comments-only", "// nothing here\n/* still nothing */\n"),
        ("crlf", "pub fn f() {\r\nstd::process::exit(0);\r\n}\r\n"),
        ("unicode-ident", "pub fn café() -> i32 { 1 }\n"),
        ("unicode-string", "pub const S: &str = \"héllo wörld café\";\n"),
        ("include-macro", "include!(\"other.rs\");\n"),
        (
            "macro-soup",
            "macro_rules! gen { () => { pub fn made() {} }; }\ngen!();\nformat_args!(\"x\");\n",
        ),
        ("unclosed", "pub fn broken() {\n"),
        ("super-at-root", "use super::thing;\n"),
        ("external-glob", "use std::*;\n"),
        ("internal-glob", "pub mod inner {}\nuse self::inner::*;\n"),
        ("dup-alias", "use std::fmt as f;\nuse std::io as f;\n"),
        ("reexport-cycle", "pub mod a {\n pub use super::b::X;\n}\npub mod b {\n pub use super::a::X;\n}\nuse crate::a::X;\n"),
        ("deep-path", "pub fn f() { a::b::c::d::e::f::g::h::i::j::k(); }\n"),
        ("many-attrs", "#[cfg(unix)]\n#[allow(dead_code)]\n#[doc = \"x\"]\npub fn f() {}\n"),
        ("path-attr", "#[path = \"other.rs\"]\npub mod alt;\n"),
        ("raw-ident", "pub fn r#match() {}\n"),
        ("byte-string", "pub const B: &[u8] = b\"\\xff\\xfe\";\n"),
        ("cfg-gated", "#[cfg(target_os = \"nonexistent\")] pub fn f() {}\n"),
    ];
    for (name, snippet) in snippets {
        let dir = unique_temp_dir(&format!("snippet-{name}"));
        write_file(&dir.join("src/lib.rs"), snippet);
        let result = analyze_crate_sources("r3snippet", &dir);
        assert!(
            result.is_ok(),
            "snippet {name:?} must not error or panic: {result:?}"
        );
    }
}

#[test]
fn snippet_markers_are_fail_closed_where_expected() {
    let flagged: &[(&str, &str, &str)] = &[
        ("parse-error", "pub fn broken() {\n", "parse-error"),
        (
            "include-macro",
            "include!(\"other.rs\");\n",
            "include-macro",
        ),
        ("super-at-root", "use super::thing;\n", "super-at-root"),
        ("glob-import", "use std::*;\n", "glob-import"),
        ("cfg-gated", "#[cfg(unix)] pub fn f() {}\n", "cfg-gated"),
    ];
    for (name, snippet, reason) in flagged {
        let dir = unique_temp_dir(&format!("marker-{name}"));
        write_file(&dir.join("src/lib.rs"), snippet);
        let analysis = analyze_crate_sources("r3marker", &dir).expect("analysis succeeds");
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == *reason),
            "snippet {name:?} must carry an {reason:?} marker, got: {:?}",
            analysis.unresolved
        );
    }
}

#[test]
fn invalid_utf8_is_fail_closed_not_panic() {
    let dir = unique_temp_dir("invalid-utf8");
    write_file(&dir.join("src/lib.rs"), "pub fn f() {}\n");
    std::fs::write(dir.join("src/lib.rs"), [0x70, 0x75, 0x62, 0xff, 0xfe, 0x0a])
        .expect("raw bytes writable");
    let result = analyze_crate_sources("r3badenc", &dir);
    assert!(
        result.is_err(),
        "invalid UTF-8 must surface as Err (fail-closed), never panic or clean"
    );
}

#[test]
fn fs_unicode_crlf_parity_and_symlink_marker() {
    // Unicode file name: discovered with its path byte-intact.
    let uni = unique_temp_dir("unicode");
    write_file(&uni.join("src/lib.rs"), "pub mod caf\u{e9};\n");
    write_file(
        &uni.join("src/caf\u{e9}.rs"),
        "pub fn f() { std::process::exit(0); }\n",
    );
    let analysis = analyze_crate_sources("r3uni", &uni).expect("analysis succeeds");
    assert!(
        analysis
            .modules
            .iter()
            .any(|module| module.path == "r3uni::caf\u{e9}"
                && module.file.to_string_lossy().ends_with("caf\u{e9}.rs")),
        "unicode module must be discovered with byte-intact path: {:?}",
        analysis.modules
    );

    // CRLF parity: identical sources modulo line endings analyze identically.
    let body = "pub mod inner {\n    pub fn f() {\n        std::process::exit(0);\n    }\n}\nuse crate::inner::f;\n";
    let lf = unique_temp_dir("lf");
    write_file(&lf.join("src/lib.rs"), body);
    let crlf = unique_temp_dir("crlf");
    write_file(&crlf.join("src/lib.rs"), &body.replace('\n', "\r\n"));
    let left = analyze_crate_sources("r3eol", &lf).expect("LF analysis succeeds");
    let right = analyze_crate_sources("r3eol", &crlf).expect("CRLF analysis succeeds");
    let shape = |analysis: &architecture_analyzer::rust_analysis::SourceAnalysis| {
        (
            analysis.modules.len(),
            analysis.module_dependencies.len(),
            analysis.api_usages.len(),
            analysis
                .api_usages
                .iter()
                .map(|usage| usage.path.clone())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(shape(&left), shape(&right), "CRLF must match LF");
}

#[cfg(unix)]
#[test]
fn symlinked_source_is_flagged_not_followed() {
    use std::os::unix::fs::symlink;
    let dir = unique_temp_dir("symlink");
    write_file(&dir.join("src/lib.rs"), "pub fn f() {}\n");
    write_file(&dir.join("src/real.rs"), "pub fn g() {}\n");
    symlink(dir.join("src/real.rs"), dir.join("src/link.rs")).expect("symlink creatable");
    let analysis = analyze_crate_sources("r3link", &dir).expect("analysis succeeds");
    assert!(
        analysis
            .unresolved
            .iter()
            .any(|item| item.reason == "symlink-skipped"),
        "symlinked source must carry a symlink-skipped marker, got: {:?}",
        analysis.unresolved
    );
}

#[test]
fn module_cycle_is_reported_and_output_is_byte_deterministic() {
    // a -> b -> a through `use` edges: AA-RS-011 must fire. `rules::check`
    // runs over a hand-built (empty) crate graph so no `cargo metadata`
    // network or fixture commit is involved.
    let dir = unique_temp_dir("cycle");
    write_file(&dir.join("src/lib.rs"), "pub mod a;\npub mod b;\n");
    // Module-level imports (as in tests/fixtures/cycles-basic): edges stay
    // module -> module so the strongly-connected component is detected.
    // Item-level imports (`use crate::b::B;`) intentionally do NOT form a
    // module cycle; that distinction is covered by the committed fixture.
    write_file(
        &dir.join("src/a.rs"),
        "use crate::b;\npub fn ping() -> u32 {\n b::pong()\n}\n",
    );
    write_file(
        &dir.join("src/b.rs"),
        "use crate::a;\npub fn pong() -> u32 {\n a::ping()\n}\n",
    );
    let analysis = analyze_crate_sources("r3cycle", &dir).expect("analysis succeeds");
    let contract = contract_for("r3cycle");
    let graph = architecture_analyzer::cargo_graph::CrateGraph::default();
    let mut sources = BTreeMap::new();
    sources.insert("r3cycle".to_string(), analysis);
    let input = architecture_analyzer::rules::AnalysisInput {
        contract: &contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &dir,
        strict: false,
    };
    let first = architecture_analyzer::rules::check(&input);
    let second = architecture_analyzer::rules::check(&input);
    assert!(
        first
            .iter()
            .any(|diagnostic| diagnostic.rule_id == "AA-RS-011"),
        "module cycle a<->b must be reported, got: {first:?}"
    );
    assert_eq!(
        architecture_analyzer::output::render_json(&first),
        architecture_analyzer::output::render_json(&second),
        "repeated checks must be byte-identical"
    );
}
