//! Rust source analysis built on `syn` (Stable Rust, no regex parsing).
//!
//! Scope: `mod` / `use` / `pub use` declarations, inline vs file modules,
//! `#[path]` attributes, `crate::` / `self::` / `super::` prefixes, scoped
//! aliases, multi-hop `pub use` tracking (visited-set guard), use-trees,
//! call/type paths, `unsafe` items, visibility.
//!
//! Explicit non-goals (recorded as `UnresolvedUsage`, never as "clean"):
//! ambiguous or cyclic re-exports, glob-import targets (external globs stay
//! `UNRESOLVED`), trait methods, macro expansion / proc macros, `include!`,
//! build.rs-generated code, `cfg` / feature-gated branches.
//!
//! Fail-closed gap inventory (R3/d): uses that may resolve through a glob
//! re-export (`glob-reexport`), call sites through an alias shadowed by a
//! same-named local binding (`shadowed-alias`, module-granular
//! approximation), uses of undeclared external crates
//! (`undeclared-external`, best-effort manifest scan), declared modules
//! with no file on disk (`missing-module-file`), and `build.rs` presence
//! (`build-script`). Written paths are preserved; only precision drops to
//! `UNRESOLVED` and a marker is added.

use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::Visit;
use thiserror::Error;

use crate::diagnostic::Precision;

#[derive(Debug, Error)]
pub enum SourceAnalysisError {
    #[error("failed to list source files under {root}: {source}")]
    Walk {
        root: String,
        #[source]
        source: walkdir::Error,
    },
    #[error("failed to read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModuleDependency {
    pub from_module: String,
    pub to_module: String,
    pub file: PathBuf,
    pub line: u32,
    pub kind: ModuleDepKind,
    pub precision: Precision,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModuleDepKind {
    ModDeclaration,
    Use,
    PubUse,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiUsage {
    pub path: String,
    /// Module containing the use site (for per-layer scoping).
    pub from_module: String,
    pub file: PathBuf,
    pub line: u32,
    pub column: u32,
    /// True for call expressions (`foo::bar(...)`), false for type paths
    /// and `use`-statement evidence. Only call paths live in the value
    /// namespace, so only they can be shadowed by a local value binding
    /// (a `let` or parameter with the alias name); type paths resolve
    /// through the type namespace and are immune to value shadowing.
    pub is_call: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnsafeUsage {
    pub file: PathBuf,
    pub line: u32,
    pub kind: UnsafeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnsafeKind {
    Block,
    Function,
    Impl,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnresolvedUsage {
    pub file: PathBuf,
    pub line: u32,
    pub reason: String,
    pub detail: String,
    /// Module whose analysis is obscured, when the producing pass knows it.
    /// `None` for file/crate-level gaps (parse errors, build scripts, ...).
    pub module: Option<String>,
}

impl UnresolvedUsage {
    pub fn new(
        file: impl Into<PathBuf>,
        line: u32,
        reason: impl Into<String>,
        detail: impl Into<String>,
        module: Option<String>,
    ) -> Self {
        Self {
            file: file.into(),
            line,
            reason: reason.into(),
            detail: detail.into(),
            module,
        }
    }
}

/// Static information about a process program argument: never guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessProgram {
    /// A string literal, recorded verbatim.
    Static(String),
    /// A macro, variable, call, or any non-literal expression. The command
    /// name is unknown to this analysis and must not be inferred.
    Dynamic,
}

/// One detected external-process construction site (`Command::new`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpawn {
    /// Resolved constructor path (`std::process::Command::new` or
    /// `tokio::process::Command::new`).
    pub path: String,
    /// Use-site module (layer classification input).
    pub from_module: String,
    pub file: PathBuf,
    pub line: u32,
    pub column: u32,
    pub program: ProcessProgram,
    /// True when the constructor's first path segment had multiple process
    /// origins (`std` and `tokio` `Command` in one scope): the concrete
    /// `Command` type cannot be pinned and is never guessed.
    pub ambiguous: bool,
}

/// Intermediate record: a `.new(...)` call site with its program argument,
/// joined with resolved API paths in [`collect_process_spawns`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawProcessCall {
    pub file: PathBuf,
    pub line: u32,
    pub column: u32,
    pub program: ProcessProgram,
}

#[derive(Debug, Clone, Default)]
pub struct SourceAnalysis {
    /// Crate name -> discovered modules (`crate_name::a::b`).
    pub modules: Vec<DiscoveredModule>,
    pub module_dependencies: Vec<ModuleDependency>,
    pub api_usages: Vec<ApiUsage>,
    pub unsafe_usages: Vec<UnsafeUsage>,
    pub unresolved: Vec<UnresolvedUsage>,
    /// Resolved external-process construction sites (`Command::new`).
    pub process_spawns: Vec<ProcessSpawn>,
    /// Intermediate `.new(...)` call records used to classify process spawns.
    pub raw_process_calls: Vec<RawProcessCall>,
    /// `use original as alias` renames seen anywhere in the crate, applied
    /// textually to call/type paths (`alias::Item` -> `original::Item`).
    /// Legacy crate-global view (kept for compatibility); resolution uses
    /// `scoped_aliases` so an alias only applies inside its defining module.
    pub aliases: std::collections::BTreeMap<String, String>,
    /// Scope-aware aliases: (`defining module`, `alias`) -> normalized original.
    /// An alias is visible only in its defining module (Rust `use` scoping:
    /// not inherited by child modules, not visible to siblings).
    pub scoped_aliases: Vec<ScopedAlias>,
    /// `pub use` re-exports: `exporting_module::exported_name` -> target path.
    /// Glob re-exports are not recorded here (targets unenumerable).
    pub reexports: Vec<Reexport>,
    /// `pub use <prefix>::*` glob re-export sources per module
    /// (`module` -> normalized `prefix`). A name used as `module::Name`
    /// may invisibly come through one of these globs, so such uses stay
    /// UNRESOLVED (`glob-reexport`) unless a direct re-export edge covers
    /// the exact name.
    pub glob_reexports: std::collections::BTreeSet<(String, String)>,
    /// Internal `use <module>::*` glob-use edges: `(using_module, target)`.
    /// Pulling a whole module invisibly also pulls its re-exports, so a
    /// glob-use of a module that itself re-exports is a gap as well.
    pub glob_uses: Vec<GlobUse>,
    /// `#[path]` / `#[cfg_attr(.., path = ..)]` module declarations per
    /// declared child path. Layout-override declarations already carry a
    /// `path-attribute` marker, so they are exempt from the
    /// `missing-module-file` check.
    pub path_attr_mods: std::collections::BTreeSet<String>,
    /// Module-granular value bindings (`let` idents, `fn` params, closure
    /// params): `(defining module, name)`. Approximate: bindings are not
    /// tracked per function body, so a binding in one function flags alias
    /// uses in sibling functions of the same module (fail-closed).
    pub local_bindings: std::collections::BTreeSet<(String, String)>,
}

/// A single `use original as alias` binding with its defining module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedAlias {
    pub scope_module: String,
    pub alias: String,
    pub original: String,
}

/// A single `pub use` re-export edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reexport {
    pub exporting_module: String,
    pub exported_name: String,
    pub target: String,
}

/// A single internal `use <target>::*` glob-use edge with its location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobUse {
    pub from_module: String,
    pub target: String,
    pub file: PathBuf,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredModule {
    pub path: String,
    pub file: PathBuf,
    pub is_inline: bool,
}

/// Analyze one workspace-member crate directory (the dir containing Cargo.toml).
pub fn analyze_crate_sources(
    crate_name: &str,
    crate_dir: &Path,
) -> Result<SourceAnalysis, SourceAnalysisError> {
    let src_dir = crate_dir.join("src");
    let mut analysis = SourceAnalysis::default();
    if !src_dir.is_dir() {
        return Ok(analysis);
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in walkdir::WalkDir::new(&src_dir).follow_links(false) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                // Never drop unanalyzed code silently: a walk failure
                // (permission denied, transient FS error) is an analysis gap.
                analysis.unresolved.push(UnresolvedUsage {
                    file: crate_dir.to_path_buf(),
                    line: 0,
                    reason: "walk-error".to_string(),
                    detail: format!("directory walk failed: {error} (fail-closed in strict mode)"),
                    module: None,
                });
                continue;
            }
        };
        let is_rs = entry
            .path()
            .extension()
            .map(|ext| ext == "rs")
            .unwrap_or(false);
        if !is_rs {
            continue;
        }
        if entry.file_type().is_symlink() {
            // With `follow_links(false)` a symlinked source is not read;
            // flag it instead of silently skipping it.
            analysis.unresolved.push(UnresolvedUsage {
                file: entry.path().to_path_buf(),
                line: 0,
                reason: "symlink-skipped".to_string(),
                detail: "symlinked source file is not followed and was not analyzed".to_string(),
                module: None,
            });
            continue;
        }
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();

    for file in files {
        let module_prefix = module_prefix_for_file(crate_name, &src_dir, &file);
        if let Some(prefix) = module_prefix.clone() {
            analysis.modules.push(DiscoveredModule {
                path: prefix,
                file: file.clone(),
                is_inline: false,
            });
        }
        let text = std::fs::read_to_string(&file).map_err(|source| SourceAnalysisError::Io {
            path: file.display().to_string(),
            source,
        })?;
        // Comments/strings are never code here: syn parses structure, so a
        // `use` inside a comment or string literal cannot be misdetected.
        let syntax = syn::parse_file(&text).map_err(|_| {
            analysis.unresolved.push(UnresolvedUsage {
                file: file.clone(),
                line: 0,
                reason: "parse-error".to_string(),
                detail: "file could not be parsed by syn; skipped (fail-closed in strict mode)"
                    .to_string(),
                module: None,
            });
            // Return a dummy error converted below; push unresolved and continue.
            SourceAnalysisError::Io {
                path: file.display().to_string(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidData, "syn parse error"),
            }
        });
        let syntax = match syntax {
            Ok(syntax) => syntax,
            Err(_) => continue,
        };
        let from_module = module_prefix
            .clone()
            .unwrap_or_else(|| crate_name.to_string());
        // Seed the inline-module stack from the file location so items in
        // `src/a/b.rs` are attributed to `crate::a::b`, not the crate root.
        let mod_stack: Vec<String> = from_module
            .split("::")
            .skip(1)
            .map(|component| component.to_string())
            .collect();
        let mut visitor = FileVisitor {
            crate_name: crate_name.to_string(),
            mod_stack,
            file: file.clone(),
            analysis: &mut analysis,
        };
        visitor.visit_file(&syntax);
    }

    // Resolve `use x as y` aliases with module scoping so that banned-API
    // and module rules see through renames without cross-module leakage.
    // An alias applies only inside its defining module (Rust `use` scoping).
    // Ambiguous bindings (same scope+alias -> distinct originals) are
    // fail-closed: left unresolved with an `ambiguous-alias` marker.
    apply_scoped_aliases(&mut analysis);

    // R5 #36: bare-relative re-export targets (`pub use leaf::Tool;` in
    // `fx::mid` where `fx::mid::leaf` exists, as in clap_builder
    // `pub use action::ArgAction;`) are ordinary intra-crate paths, not
    // external crates. Attribute the exporting crate head when the head is
    // provably a child module from the discovered file layout; otherwise
    // leave headless so `check_undeclared_externals` stays fail-closed
    // (AA-RS-008, no dep guessing, no full type resolution).
    attribute_bare_reexport_targets(&mut analysis, crate_name, crate_dir);

    // Resolve `pub use` re-exports transitively (multi-hop) with a
    // visited-set recursion guard. Resolved origins are ADDED alongside the
    // written path (attribution preserved). Ambiguous targets and cycles
    // stay UNRESOLVED (fail-closed); external-glob dependencies are never
    // resolved to CONFIRMED here.
    resolve_reexports(&mut analysis);

    // Join resolved API paths with recorded `.new(..)` call sites: only real
    // `std::process::Command` / `tokio::process::Command` constructors become
    // process spawn sites. Aliases are already applied above.
    collect_process_spawns(&mut analysis);

    // Names used as `module::Name` may invisibly come through a glob
    // re-export of that module; glob-uses of a re-exporting module
    // invisibly pull re-exported names in. Both stay UNRESOLVED
    // (`glob-reexport`) unless a direct re-export edge covers the name.
    check_glob_reexports(&mut analysis);

    // A `use` of an external crate that the manifest never declares can
    // neither build nor be resolved: flag it instead of treating the
    // written path as a clean dependency.
    check_undeclared_externals(&mut analysis, crate_name, crate_dir);

    // A declared non-inline module with no discovered file (and no
    // `#[path]` layout override, which is flagged separately) selects a
    // file that is not on disk: cfg-gated selection or a broken layout.
    check_missing_module_files(&mut analysis);

    // `build.rs` generates code at compile time (`OUT_DIR`); its output is
    // never scanned, so its presence is an analysis gap by construction.
    if crate_dir.join("build.rs").is_file() {
        analysis.unresolved.push(UnresolvedUsage {
            file: crate_dir.join("build.rs"),
            line: 0,
            reason: "build-script".to_string(),
            detail: "build.rs generates code at compile time; generated items are not analyzed (fail-closed in strict mode)"
                .to_string(),
            module: None,
        });
    }

    // Dedupe modules discovered both via `mod` declarations and file scan.
    {
        let mut seen = std::collections::HashSet::new();
        analysis
            .modules
            .retain(|module| seen.insert(module.path.clone()));
        analysis.modules.sort_by(|a, b| a.path.cmp(&b.path));
    }
    analysis.module_dependencies.sort_by(|a, b| {
        (&a.from_module, &a.to_module, &a.file, a.line).cmp(&(
            &b.from_module,
            &b.to_module,
            &b.file,
            b.line,
        ))
    });
    Ok(analysis)
}

/// `src/main.rs` / `src/lib.rs` map to the crate root; `src/a/b.rs` maps to
/// `crate::a::b`; `src/a/b/mod.rs` maps to `crate::a::b`.
fn module_prefix_for_file(crate_name: &str, src_dir: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(src_dir).ok()?;
    let mut components: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect();
    let file_name = components.pop()?;
    if file_name == "main.rs" || file_name == "lib.rs" {
        if components.is_empty() {
            return Some(crate_name.to_string());
        }
    } else if file_name == "mod.rs" {
        // keep directory components
    } else {
        components.push(file_name.strip_suffix(".rs")?.to_string());
    }
    if components.is_empty() {
        Some(crate_name.to_string())
    } else {
        Some(format!("{crate_name}::{}", components.join("::")))
    }
}

struct FileVisitor<'a> {
    crate_name: String,
    mod_stack: Vec<String>,
    file: PathBuf,
    analysis: &'a mut SourceAnalysis,
}

impl<'a> FileVisitor<'a> {
    fn current_module(&self) -> String {
        if self.mod_stack.is_empty() {
            self.crate_name.clone()
        } else {
            format!("{}::{}", self.crate_name, self.mod_stack.join("::"))
        }
    }

    /// Record a `#[cfg]` / gating `#[cfg_attr]` gate (fail-closed)
    /// at the attribute's line. Callers still analyze the gated node as
    /// written (flagged-but-analyzed).
    fn record_cfg_gate(&mut self, attr: &syn::Attribute) {
        let (line, _) = line_of(attr.path().span());
        self.analysis.unresolved.push(UnresolvedUsage {
            file: self.file.clone(),
            line,
            reason: "cfg-gated".to_string(),
            detail: "item is #[cfg]-gated; all branches analyzed as written, gating not resolved"
                .to_string(),
            module: Some(self.current_module()),
        });
    }

    /// Record a macro invocation as an analysis gap, unless it provably
    /// introduces no module dependencies (formatting, assertion, data
    /// embedding helpers from `std`).
    fn record_macro(&mut self, name: &str, line: u32) {
        if name == "include" {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "include-macro".to_string(),
                detail: "`include!` pulls in out-of-tree code; not analyzed (UNSUPPORTED)"
                    .to_string(),
                module: Some(self.current_module()),
            });
        } else if !is_benign_macro(name) {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "macro-expansion".to_string(),
                detail: format!(
                    "macro invocation `{name}!` is not expanded; dependencies inside are unresolved"
                ),
                module: Some(self.current_module()),
            });
        }
    }
}

fn line_of(span: proc_macro2::Span) -> (u32, u32) {
    (span.start().line as u32, span.start().column as u32)
}

/// True for a single gating attribute: `#[cfg(..)]` always gates, while
/// `#[cfg_attr(..)]` gates when it conditionally applies something that
/// gates: a granted `#[cfg(..)]` (directly or through a nested
/// `#[cfg_attr(..)]`), a `path = ..` layout override, or an unanalyzable
/// payload (fail-closed). Benign helpers (`derive`, lint levels, `doc`,
/// ...) merely enable helpers and are not gating. Conditions are never
/// evaluated (no cfg engine); the node is still analyzed as written.
fn is_cfg_gate_attr(attr: &syn::Attribute) -> bool {
    if attr.path().is_ident("cfg") {
        return true;
    }
    if attr.path().is_ident("cfg_attr") {
        return cfg_attr_is_gate(attr);
    }
    false
}

/// True if any attribute gates compilation (see [`is_cfg_gate_attr`]): the
/// node is conditionally compiled, so gating is not resolved (fail-closed
/// marker) while the node is still analyzed as written.
fn has_cfg_gate(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(is_cfg_gate_attr)
}

/// Payload paths provably unable to gate compilation or move layout when
/// applied conditionally: lint levels, documentation, and inert codegen
/// hints. `derive` only adds impls. Anything else applied conditionally
/// is either gating (`cfg`, nested `cfg_attr`, `path`) or unanalyzable
/// (fail-closed gate).
fn is_benign_cfg_attr_payload(path: &syn::Path) -> bool {
    [
        "allow",
        "warn",
        "deny",
        "forbid",
        "derive",
        "doc",
        "deprecated",
        "must_use",
        "inline",
        "cold",
        "track_caller",
    ]
    .iter()
    .any(|name| path.is_ident(name))
}

/// Split a `cfg_attr` argument list at top-level commas. Delimited groups
/// are single `TokenTree`s, so commas inside `(...)` / `[...]` / `{...}`
/// are preserved. The first segment is the condition (never evaluated: no
/// cfg engine, no feature/target expansion); the rest are the
/// conditionally-applied attribute payloads.
fn split_top_level_commas(tokens: &proc_macro2::TokenStream) -> Vec<proc_macro2::TokenStream> {
    let mut segments = vec![proc_macro2::TokenStream::new()];
    for token in tokens.clone() {
        if let proc_macro2::TokenTree::Punct(punct) = &token {
            if punct.as_char() == ',' && punct.spacing() == proc_macro2::Spacing::Alone {
                segments.push(proc_macro2::TokenStream::new());
                continue;
            }
        }
        segments
            .last_mut()
            .expect("segments never empty")
            .extend([token]);
    }
    segments
}

/// True if one conditionally-applied `cfg_attr` payload gates compilation:
/// a granted `cfg`, a nested `cfg_attr` that itself gates, a `path = ..`
/// layout override, or anything unanalyzable (fail-closed). A `path`
/// buried inside another payload's arguments (`foo(path = ..)`) or inside
/// a string literal is not layout; only a top-level `path = ..` payload
/// (directly or through a nested `cfg_attr`) moves the module file.
fn cfg_attr_payload_gates(payload: &proc_macro2::TokenStream) -> bool {
    let meta = match syn::parse2::<syn::Meta>(payload.clone()) {
        Ok(meta) => meta,
        // Unparseable payload: unanalyzable, stays fail-closed.
        Err(_) => return true,
    };
    match &meta {
        // Bare `cfg` grants a gate; benign names are inert; anything else
        // is an unknown conditional attribute (fail-closed).
        syn::Meta::Path(path) => !is_benign_cfg_attr_payload(path),
        syn::Meta::List(list) => {
            if list.path.is_ident("cfg") {
                return true;
            }
            if list.path.is_ident("cfg_attr") {
                return cfg_attr_tokens_gate(&list.tokens);
            }
            !is_benign_cfg_attr_payload(&list.path)
        }
        // Only the layout attribute gates here; other `key = value` forms
        // (`my_path = ..`, `doc = ..`) are inert metadata (F3 attr-spec).
        syn::Meta::NameValue(named) => named.path.is_ident("path"),
    }
}

/// True if any payload of a `cfg_attr` argument list gates compilation.
/// The condition (first comma segment) is never evaluated.
fn cfg_attr_tokens_gate(tokens: &proc_macro2::TokenStream) -> bool {
    let mut segments = split_top_level_commas(tokens);
    if segments.is_empty() {
        return false;
    }
    segments.remove(0); // condition: not evaluated
    segments.iter().any(cfg_attr_payload_gates)
}

/// True if one conditionally-applied `cfg_attr` payload is a layout
/// override: a top-level `path = ..` assignment, directly or through a
/// nested `cfg_attr`.
fn cfg_attr_payload_has_path(payload: &proc_macro2::TokenStream) -> bool {
    match syn::parse2::<syn::Meta>(payload.clone()) {
        Ok(syn::Meta::NameValue(named)) => named.path.is_ident("path"),
        Ok(syn::Meta::List(list)) if list.path.is_ident("cfg_attr") => {
            cfg_attr_tokens_have_path(&list.tokens)
        }
        // Unparseable payloads gate (fail-closed) but are not provably
        // layout; other payload shapes never move the module file.
        Ok(_) | Err(_) => false,
    }
}

/// True if any payload of a `cfg_attr` argument list is a `path = ..`
/// layout override (directly or through a nested `cfg_attr`).
fn cfg_attr_tokens_have_path(tokens: &proc_macro2::TokenStream) -> bool {
    let mut segments = split_top_level_commas(tokens);
    if segments.is_empty() {
        return false;
    }
    segments.remove(0); // condition: not evaluated
    segments.iter().any(cfg_attr_payload_has_path)
}

/// True for a `#[cfg_attr(..)]` that gates compilation (see
/// [`cfg_attr_payload_gates`]). `#[cfg_attr]` without an argument list
/// applies nothing and never gates.
fn cfg_attr_is_gate(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg_attr") {
        return false;
    }
    match &attr.meta {
        syn::Meta::List(list) => cfg_attr_tokens_gate(&list.tokens),
        _ => false,
    }
}

/// True for `#[cfg_attr(.., path = "..")]` (structural payload parsing:
/// a top-level `path = ..` payload, directly or through a nested
/// `cfg_attr`). The `cfg_attr` condition itself is not evaluated; a
/// `path =` assignment guarded by it is treated as a non-standard layout
/// override.
fn cfg_attr_has_path_assign(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg_attr") {
        return false;
    }
    match &attr.meta {
        syn::Meta::List(list) => cfg_attr_tokens_have_path(&list.tokens),
        _ => false,
    }
}

/// True for `#[path = ".."]` or `#[cfg_attr(.., path = "..")]` (best-effort).
/// The `cfg_attr` condition itself is not evaluated; a top-level `path =`
/// payload guarded by it is treated as a non-standard layout override.
fn has_path_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if attr.path().is_ident("path") {
            matches!(attr.meta, syn::Meta::NameValue(_))
        } else if attr.path().is_ident("cfg_attr") {
            cfg_attr_has_path_assign(attr)
        } else {
            false
        }
    })
}

/// Attributes of any `syn::Item` variant (empty for verbatim/unknown).
fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(item) => &item.attrs,
        syn::Item::Enum(item) => &item.attrs,
        syn::Item::ExternCrate(item) => &item.attrs,
        syn::Item::Fn(item) => &item.attrs,
        syn::Item::ForeignMod(item) => &item.attrs,
        syn::Item::Impl(item) => &item.attrs,
        syn::Item::Macro(item) => &item.attrs,
        syn::Item::Mod(item) => &item.attrs,
        syn::Item::Static(item) => &item.attrs,
        syn::Item::Struct(item) => &item.attrs,
        syn::Item::Trait(item) => &item.attrs,
        syn::Item::TraitAlias(item) => &item.attrs,
        syn::Item::Type(item) => &item.attrs,
        syn::Item::Union(item) => &item.attrs,
        syn::Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

/// Attributes of any `syn::ImplItem` variant (empty for verbatim).
fn impl_item_attrs(item: &syn::ImplItem) -> &[syn::Attribute] {
    match item {
        syn::ImplItem::Const(item) => &item.attrs,
        syn::ImplItem::Fn(item) => &item.attrs,
        syn::ImplItem::Macro(item) => &item.attrs,
        syn::ImplItem::Type(item) => &item.attrs,
        _ => &[],
    }
}

/// Attributes of any `syn::TraitItem` variant (empty for verbatim).
fn trait_item_attrs(item: &syn::TraitItem) -> &[syn::Attribute] {
    match item {
        syn::TraitItem::Const(item) => &item.attrs,
        syn::TraitItem::Fn(item) => &item.attrs,
        syn::TraitItem::Macro(item) => &item.attrs,
        syn::TraitItem::Type(item) => &item.attrs,
        _ => &[],
    }
}

/// Attributes of any `syn::ForeignItem` variant (empty for verbatim).
fn foreign_item_attrs(item: &syn::ForeignItem) -> &[syn::Attribute] {
    match item {
        syn::ForeignItem::Fn(item) => &item.attrs,
        syn::ForeignItem::Static(item) => &item.attrs,
        syn::ForeignItem::Type(item) => &item.attrs,
        syn::ForeignItem::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// Attributes of any `syn::Expr` variant (empty for verbatim). The statement
/// parser pushes outer attributes on expression statements down onto the
/// inner expression, so `visit_stmt` inspects these for gates.
fn expr_attrs(expr: &syn::Expr) -> &[syn::Attribute] {
    match expr {
        syn::Expr::Array(expr) => &expr.attrs,
        syn::Expr::Assign(expr) => &expr.attrs,
        syn::Expr::Async(expr) => &expr.attrs,
        syn::Expr::Await(expr) => &expr.attrs,
        syn::Expr::Binary(expr) => &expr.attrs,
        syn::Expr::Block(expr) => &expr.attrs,
        syn::Expr::Break(expr) => &expr.attrs,
        syn::Expr::Call(expr) => &expr.attrs,
        syn::Expr::Cast(expr) => &expr.attrs,
        syn::Expr::Closure(expr) => &expr.attrs,
        syn::Expr::Const(expr) => &expr.attrs,
        syn::Expr::Continue(expr) => &expr.attrs,
        syn::Expr::Field(expr) => &expr.attrs,
        syn::Expr::ForLoop(expr) => &expr.attrs,
        syn::Expr::Group(expr) => &expr.attrs,
        syn::Expr::If(expr) => &expr.attrs,
        syn::Expr::Index(expr) => &expr.attrs,
        syn::Expr::Infer(expr) => &expr.attrs,
        syn::Expr::Let(expr) => &expr.attrs,
        syn::Expr::Lit(expr) => &expr.attrs,
        syn::Expr::Loop(expr) => &expr.attrs,
        syn::Expr::Macro(expr) => &expr.attrs,
        syn::Expr::Match(expr) => &expr.attrs,
        syn::Expr::MethodCall(expr) => &expr.attrs,
        syn::Expr::Paren(expr) => &expr.attrs,
        syn::Expr::Path(expr) => &expr.attrs,
        syn::Expr::Range(expr) => &expr.attrs,
        syn::Expr::RawAddr(expr) => &expr.attrs,
        syn::Expr::Reference(expr) => &expr.attrs,
        syn::Expr::Repeat(expr) => &expr.attrs,
        syn::Expr::Return(expr) => &expr.attrs,
        syn::Expr::Struct(expr) => &expr.attrs,
        syn::Expr::Try(expr) => &expr.attrs,
        syn::Expr::TryBlock(expr) => &expr.attrs,
        syn::Expr::Tuple(expr) => &expr.attrs,
        syn::Expr::Unary(expr) => &expr.attrs,
        syn::Expr::Unsafe(expr) => &expr.attrs,
        syn::Expr::While(expr) => &expr.attrs,
        syn::Expr::Yield(expr) => &expr.attrs,
        syn::Expr::Verbatim(_) => &[],
        _ => &[],
    }
}

/// Attributes carrying a potential gate on a statement.
///
/// `Stmt::Local` (`let`) and `Stmt::Macro` carry their own attributes.
/// `Stmt::Item` attributes live on the inner item and are reported by
/// `visit_item`, so they are skipped here to avoid double markers.
/// `Stmt::Expr` outer attributes are pushed down by the parser onto the
/// inner expression, so the expression's own attributes are inspected.
fn stmt_cfg_attrs(stmt: &syn::Stmt) -> &[syn::Attribute] {
    match stmt {
        syn::Stmt::Local(local) => &local.attrs,
        syn::Stmt::Macro(stmt_macro) => &stmt_macro.attrs,
        syn::Stmt::Item(_) => &[],
        syn::Stmt::Expr(expr, _) => expr_attrs(expr),
    }
}

impl<'a> Visit<'_> for FileVisitor<'a> {
    fn visit_file(&mut self, node: &syn::File) {
        // `#![cfg(..)]` at the file top gates the whole file.
        if !has_cfg_gate(&node.attrs) {
            syn::visit::visit_file(self, node);
            return;
        }
        if let Some(attr) = node.attrs.iter().find(|attr| is_cfg_gate_attr(attr)) {
            let (line, _) = line_of(attr.path().span());
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "cfg-gated".to_string(),
                detail: "file has a #![cfg(..)] gate; all branches analyzed as written, gating not resolved"
                    .to_string(),
                module: Some(self.current_module()),
            });
        }
        syn::visit::visit_file(self, node);
    }

    fn visit_item(&mut self, node: &syn::Item) {
        // `#[cfg]` / gating `#[cfg_attr]` on any item: record the
        // gate (fail-closed) but still analyze the item as written (all
        // branches analyzed).
        if let Some(attr) = item_attrs(node).iter().find(|attr| is_cfg_gate_attr(attr)) {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_item(self, node);
    }

    fn visit_item_mod(&mut self, node: &syn::ItemMod) {
        let (line, _) = line_of(node.mod_token.span);
        let name = node.ident.to_string();
        let parent = self.current_module();
        let child = format!("{parent}::{name}");
        // `#[path]` (or `#[cfg_attr(.., path = ..)]`) overrides the default
        // file layout; record the declared module regardless and flag
        // path-attribute cases for attention. The `cfg_attr` condition is
        // not evaluated (best effort): any `path =` inside is flagged.
        let has_path_attr = has_path_attr(&node.attrs);
        self.analysis.module_dependencies.push(ModuleDependency {
            from_module: parent.clone(),
            to_module: child.clone(),
            file: self.file.clone(),
            line,
            kind: ModuleDepKind::ModDeclaration,
            precision: Precision::Confirmed,
        });
        if has_path_attr {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "path-attribute".to_string(),
                detail: format!("module '{child}' uses #[path]; file layout is non-standard"),
                module: Some(parent.clone()),
            });
            // Layout-override declarations are already flagged above, so
            // the `missing-module-file` check exempts them.
            self.analysis.path_attr_mods.insert(child.clone());
        }
        if node.content.is_some() {
            self.analysis.modules.push(DiscoveredModule {
                path: child,
                file: self.file.clone(),
                is_inline: true,
            });
            // Track nesting so items inside the inline module are attributed
            // to the child module, not the enclosing file.
            self.mod_stack.push(name);
            if let Some((_, items)) = &node.content {
                for item in items {
                    self.visit_item(item);
                }
            }
            self.mod_stack.pop();
        } else {
            // A non-inline declaration without a discovered file is NOT
            // recorded here: `analysis.modules` must contain only
            // file-backed (or inline) modules so that
            // `check_missing_module_files` can tell a declared-but-absent
            // module apart from one the file scan actually found.
            // Recording the declaration itself would make the missing-file
            // check vacuously pass (every declaration would "discover"
            // its own target). The `ModDeclaration` dependency edge above
            // still records the declaration for the check to inspect.
        }
    }

    fn visit_item_use(&mut self, node: &syn::ItemUse) {
        let (line, _) = line_of(node.use_token.span);
        let kind = if matches!(node.vis, syn::Visibility::Public(_)) {
            ModuleDepKind::PubUse
        } else {
            ModuleDepKind::Use
        };
        // Glob imports cannot be resolved syntactically in general: record
        // the dependency and add an UNRESOLVED marker (fail-closed in strict
        // mode). Exception: crate-internal globs (`super::*`, `self::*`,
        // `crate::*`) provably stay inside the current crate, so layer
        // classification (which inherits the crate layer) loses nothing and
        // no marker is emitted for them.
        // `super::` at the crate root has no parent to resolve to: the
        // textual fallback would degrade to a bare name (false negative),
        // so flag it as unresolved instead.
        let current = self.current_module();
        if use_tree_root(&node.tree).as_deref() == Some("super") && !current.contains("::") {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "super-at-root".to_string(),
                detail: "`super::` at the crate root has no parent module; target unresolved"
                    .to_string(),
                module: Some(self.current_module()),
            });
        }
        let mut is_glob = false;
        let mut paths = Vec::new();
        let mut glob_prefixes = Vec::new();
        let mut renames: Vec<(String, String)> = Vec::new();
        // Scope-aware alias collection: `as` bindings are recorded with the
        // defining module so later rewriting does not leak across modules.
        // `collect_use_paths` also keeps the legacy crate-global `aliases`
        // map populated for compatibility.
        let scope_module = current.clone();
        // Only normalize entries pushed by THIS `use` statement: matching
        // all historical (scope, alias) entries would let a later duplicate
        // alias silently clobber an earlier one (fail-open last-writer).
        let alias_start = self.analysis.scoped_aliases.len();
        collect_use_paths(
            &node.tree,
            String::new(),
            &mut paths,
            &mut is_glob,
            &mut glob_prefixes,
            &scope_module,
            &mut self.analysis.aliases,
            &mut self.analysis.scoped_aliases,
            &mut renames,
        );
        // Record `pub use` re-export edges (non-glob only; glob targets are
        // unenumerable and stay UNRESOLVED). `renames` maps raw original ->
        // alias so `pub use foo::Bar as Baz` exports `Baz`, not `Bar`.
        let is_pub = matches!(kind, ModuleDepKind::PubUse);
        if is_pub && !is_glob {
            let rename_by_original: std::collections::BTreeMap<&str, &str> = renames
                .iter()
                .map(|(original, alias)| (original.as_str(), alias.as_str()))
                .collect();
            for raw in &paths {
                let normalized = normalize_use_path(&current, raw);
                let exported_name = rename_by_original
                    .get(raw.as_str())
                    .map(|alias| (*alias).to_string())
                    .unwrap_or_else(|| {
                        normalized
                            .rsplit("::")
                            .next()
                            .unwrap_or(&normalized)
                            .to_string()
                    });
                // Normalize alias originals stored during collection: they
                // were recorded raw; fix up the matching scoped entry now
                // that the normalized target is known.
                // Normalize only this statement's scoped entries (see alias_start).
                for entry in &mut self.analysis.scoped_aliases[alias_start..] {
                    if entry.scope_module == current
                        && Some(entry.alias.as_str())
                            == rename_by_original.get(raw.as_str()).copied()
                    {
                        entry.original = normalized.clone();
                    }
                }
                self.analysis.reexports.push(Reexport {
                    exporting_module: current.clone(),
                    exported_name,
                    target: normalized,
                });
            }
        } else if is_pub && is_glob {
            // Glob re-exports stay unresolved by construction (no edges).
            // Normalize only this statement's scoped aliases (see alias_start).
            for (raw, alias) in &renames {
                let normalized = normalize_use_path(&current, raw);
                for entry in &mut self.analysis.scoped_aliases[alias_start..] {
                    if entry.scope_module == current && &entry.alias == alias {
                        entry.original = normalized.clone();
                    }
                }
            }
        } else {
            // Plain `use ... as ...`: normalize only this statement's scoped
            // alias originals (see alias_start).
            for (raw, alias) in &renames {
                let normalized = normalize_use_path(&current, raw);
                for entry in &mut self.analysis.scoped_aliases[alias_start..] {
                    if entry.scope_module == current && &entry.alias == alias {
                        entry.original = normalized.clone();
                    }
                }
            }
        }
        let internal_glob = is_glob
            && !glob_prefixes.is_empty()
            && glob_prefixes
                .iter()
                .all(|prefix| is_internal_prefix(&current, prefix));
        for path in paths {
            let normalized = normalize_use_path(&current, &path);
            self.analysis.module_dependencies.push(ModuleDependency {
                from_module: current.clone(),
                to_module: normalized.clone(),
                file: self.file.clone(),
                line,
                kind: kind.clone(),
                precision: if is_glob && !internal_glob {
                    Precision::Unresolved
                } else {
                    Precision::Confirmed
                },
            });
            self.analysis.api_usages.push(ApiUsage {
                path: normalized,
                from_module: current.clone(),
                file: self.file.clone(),
                line,
                column: 0,
                is_call: false,
            });
        }
        if is_glob && !internal_glob {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "glob-import".to_string(),
                detail: "use of `*` glob import; exact targets are unresolved".to_string(),
                module: Some(current.clone()),
            });
        }
        // Glob edges are inventoried for the `glob-reexport` post-pass: a
        // `pub use` glob (internal or external) hides re-export origins,
        // while an internal glob-use of a re-exporting module invisibly
        // pulls those names in. (The post-pass runs after all files are
        // visited; order-independent.) External plain-`use` globs are
        // already UNRESOLVED with their own marker, so only internal ones
        // join `glob_uses`.
        if is_glob && is_pub {
            for prefix in &glob_prefixes {
                let normalized = normalize_use_path(&current, prefix);
                self.analysis
                    .glob_reexports
                    .insert((current.clone(), normalized));
            }
        }
        if is_glob && !is_pub && internal_glob {
            for prefix in &glob_prefixes {
                let normalized = normalize_use_path(&current, prefix);
                self.analysis.glob_uses.push(GlobUse {
                    from_module: current.clone(),
                    target: normalized,
                    file: self.file.clone(),
                    line,
                });
            }
        }
        // `use` trees are fully handled above; do not recurse into them as
        // expression paths.
    }

    fn visit_expr_call(&mut self, node: &syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref() {
            let text = path_to_string(&path.path);
            let (line, column) = line_of(path.path.span());
            let from_module = self.current_module();
            // Record every `.new(..)` call with its first argument so a later
            // pass can join it with the resolved API path and classify real
            // process spawns. The program name is only ever the literal text
            // or `Dynamic`; it is never inferred.
            if path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "new")
            {
                if let Some(first) = node.args.first() {
                    self.analysis.raw_process_calls.push(RawProcessCall {
                        file: self.file.clone(),
                        line,
                        column,
                        program: classify_program(first),
                    });
                }
            }
            self.analysis.api_usages.push(ApiUsage {
                path: text,
                from_module,
                file: self.file.clone(),
                line,
                column,
                is_call: true,
            });
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_type_path(&mut self, node: &syn::TypePath) {
        let text = path_to_string(&node.path);
        let (line, column) = line_of(node.path.span());
        let from_module = self.current_module();
        self.analysis.api_usages.push(ApiUsage {
            path: text,
            from_module,
            file: self.file.clone(),
            line,
            column,
            is_call: false,
        });
        syn::visit::visit_type_path(self, node);
    }

    fn visit_expr_macro(&mut self, node: &syn::ExprMacro) {
        let (line, _) = line_of(node.mac.path.span());
        self.record_macro(&path_to_string(&node.mac.path), line);
        // Do not recurse: macro contents are token soup, not resolved syntax.
    }

    fn visit_item_macro(&mut self, node: &syn::ItemMacro) {
        let (line, _) = line_of(node.mac.path.span());
        self.record_macro(&path_to_string(&node.mac.path), line);
        // Do not recurse: macro contents are token soup, not resolved syntax.
    }

    fn visit_expr_unsafe(&mut self, node: &syn::ExprUnsafe) {
        let (line, _) = line_of(node.unsafe_token.span);
        self.analysis.unsafe_usages.push(UnsafeUsage {
            file: self.file.clone(),
            line,
            kind: UnsafeKind::Block,
        });
        syn::visit::visit_expr_unsafe(self, node);
    }

    fn visit_item_fn(&mut self, node: &syn::ItemFn) {
        if node.sig.unsafety.is_some() {
            let (line, _) = line_of(node.sig.fn_token.span);
            self.analysis.unsafe_usages.push(UnsafeUsage {
                file: self.file.clone(),
                line,
                kind: UnsafeKind::Function,
            });
        }
        // Function parameters live in the value namespace: a parameter with
        // the same name as an import alias shadows the alias at call sites
        // (module-granular approximation, see `local_bindings`).
        let scope = self.current_module();
        let mut bindings = Vec::new();
        for input in &node.sig.inputs {
            if let syn::FnArg::Typed(typed) = input {
                collect_pat_idents(&typed.pat, &mut bindings);
            }
        }
        for name in bindings {
            self.analysis.local_bindings.insert((scope.clone(), name));
        }
        syn::visit::visit_item_fn(self, node);
    }

    fn visit_local(&mut self, node: &syn::Local) {
        // `let` bindings live in the value namespace (same approximation).
        let scope = self.current_module();
        let mut bindings = Vec::new();
        collect_pat_idents(&node.pat, &mut bindings);
        for name in bindings {
            self.analysis.local_bindings.insert((scope.clone(), name));
        }
        syn::visit::visit_local(self, node);
    }

    fn visit_expr_closure(&mut self, node: &syn::ExprClosure) {
        // Closure parameters are value bindings too (same approximation).
        let scope = self.current_module();
        let mut bindings = Vec::new();
        for input in &node.inputs {
            collect_pat_idents(input, &mut bindings);
        }
        for name in bindings {
            self.analysis.local_bindings.insert((scope.clone(), name));
        }
        syn::visit::visit_expr_closure(self, node);
    }

    fn visit_item_impl(&mut self, node: &syn::ItemImpl) {
        if node.unsafety.is_some() {
            let (line, _) = line_of(node.impl_token.span);
            self.analysis.unsafe_usages.push(UnsafeUsage {
                file: self.file.clone(),
                line,
                kind: UnsafeKind::Impl,
            });
        }
        syn::visit::visit_item_impl(self, node);
    }

    fn visit_impl_item(&mut self, node: &syn::ImplItem) {
        // Gated assoc item (e.g. `#[cfg]` method): flag the gate but still
        // analyze the item as written (flagged-but-analyzed).
        if let Some(attr) = impl_item_attrs(node)
            .iter()
            .find(|attr| is_cfg_gate_attr(attr))
        {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_impl_item(self, node);
    }

    fn visit_trait_item(&mut self, node: &syn::TraitItem) {
        // Same flagged-but-analyzed semantics as `visit_item`.
        if let Some(attr) = trait_item_attrs(node)
            .iter()
            .find(|attr| is_cfg_gate_attr(attr))
        {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_trait_item(self, node);
    }

    fn visit_field(&mut self, node: &syn::Field) {
        // Same flagged-but-analyzed semantics as `visit_item`.
        if let Some(attr) = node.attrs.iter().find(|attr| is_cfg_gate_attr(attr)) {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_field(self, node);
    }

    fn visit_variant(&mut self, node: &syn::Variant) {
        // Same flagged-but-analyzed semantics as `visit_item`.
        if let Some(attr) = node.attrs.iter().find(|attr| is_cfg_gate_attr(attr)) {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_variant(self, node);
    }

    fn visit_foreign_item(&mut self, node: &syn::ForeignItem) {
        // Same flagged-but-analyzed semantics as `visit_item`.
        if let Some(attr) = foreign_item_attrs(node)
            .iter()
            .find(|attr| is_cfg_gate_attr(attr))
        {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_foreign_item(self, node);
    }

    fn visit_stmt(&mut self, node: &syn::Stmt) {
        // Same flagged-but-analyzed semantics as `visit_item`. `Stmt::Item`
        // gates are reported by `visit_item` on the inner item.
        if let Some(attr) = stmt_cfg_attrs(node)
            .iter()
            .find(|attr| is_cfg_gate_attr(attr))
        {
            self.record_cfg_gate(attr);
        }
        syn::visit::visit_stmt(self, node);
    }
}

/// Macros that provably introduce no module dependencies: formatting,
/// assertion, introspection, and allocation helpers from `std`. Everything
/// else is recorded as unresolved (fail-closed in strict mode).
fn is_benign_macro(name: &str) -> bool {
    matches!(
        name,
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "concat"
            | "dbg"
            | "env"
            | "eprint"
            | "eprintln"
            | "file"
            | "format"
            | "format_args"
            | "include_bytes"
            | "include_str"
            | "line"
            | "column"
            | "matches"
            | "option_env"
            | "panic"
            | "print"
            | "println"
            | "stringify"
            | "todo"
            | "unimplemented"
            | "unreachable"
            | "vec"
            | "write"
            | "writeln"
    )
}

#[allow(clippy::too_many_arguments)]
fn collect_use_paths(
    tree: &syn::UseTree,
    prefix: String,
    out: &mut Vec<String>,
    is_glob: &mut bool,
    glob_prefixes: &mut Vec<String>,
    scope_module: &str,
    legacy_aliases: &mut std::collections::BTreeMap<String, String>,
    scoped_aliases: &mut Vec<ScopedAlias>,
    renames: &mut Vec<(String, String)>,
) {
    match tree {
        syn::UseTree::Path(path) => {
            let next = if prefix.is_empty() {
                path.ident.to_string()
            } else {
                format!("{prefix}::{}", path.ident)
            };
            collect_use_paths(
                &path.tree,
                next,
                out,
                is_glob,
                glob_prefixes,
                scope_module,
                legacy_aliases,
                scoped_aliases,
                renames,
            );
        }
        syn::UseTree::Name(name) => {
            let full = if prefix.is_empty() {
                name.ident.to_string()
            } else {
                format!("{prefix}::{}", name.ident)
            };
            out.push(full);
        }
        syn::UseTree::Rename(rename) => {
            // `use foo as bar`: dependency target is the original path;
            // remember the rename scoped to the defining module so call
            // sites through `bar` resolve to `foo` without leaking into
            // sibling modules. The legacy crate-global map is also kept.
            let original = if prefix.is_empty() {
                rename.ident.to_string()
            } else {
                format!("{prefix}::{}", rename.ident)
            };
            let alias = rename.rename.to_string();
            legacy_aliases.insert(alias.clone(), original.clone());
            scoped_aliases.push(ScopedAlias {
                scope_module: scope_module.to_string(),
                alias: alias.clone(),
                // Normalized later in `visit_item_use` (needs `current`).
                original: original.clone(),
            });
            renames.push((original.clone(), alias));
            out.push(original);
        }
        syn::UseTree::Glob(_) => {
            *is_glob = true;
            if !prefix.is_empty() {
                glob_prefixes.push(prefix.clone());
                out.push(prefix);
            }
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_use_paths(
                    item,
                    prefix.clone(),
                    out,
                    is_glob,
                    glob_prefixes,
                    scope_module,
                    legacy_aliases,
                    scoped_aliases,
                    renames,
                );
            }
        }
    }
}

/// A glob prefix that provably stays inside the current crate.
/// `super`/`self`/`crate` are crate-relative by definition; anything else
/// (including an external crate name) is not.
fn is_internal_prefix(from_module: &str, prefix: &str) -> bool {
    if prefix == "super" || prefix == "self" || prefix == "crate" {
        return true;
    }
    let crate_name = from_module.split("::").next().unwrap_or(from_module);
    normalize_use_path(from_module, prefix).starts_with(&format!("{crate_name}::"))
}

/// Root identifier of a `use` tree (`foo` for `use foo::bar`).
fn use_tree_root(tree: &syn::UseTree) -> Option<String> {
    match tree {
        syn::UseTree::Path(path) => Some(path.ident.to_string()),
        syn::UseTree::Name(name) => Some(name.ident.to_string()),
        syn::UseTree::Rename(rename) => Some(rename.ident.to_string()),
        syn::UseTree::Glob(_) | syn::UseTree::Group(_) => None,
    }
}

fn normalize_use_path(from_module: &str, raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("crate::") {
        let crate_name = from_module.split("::").next().unwrap_or(from_module);
        format!("{crate_name}::{rest}")
    } else if let Some(rest) = raw.strip_prefix("self::") {
        format!("{from_module}::{rest}")
    } else if raw.starts_with("super::") {
        // Resolve one level textually; deeper chains stay approximate.
        let mut parts: Vec<&str> = from_module.split("::").collect();
        let mut rest = raw;
        while let Some(stripped) = rest.strip_prefix("super::") {
            parts.pop();
            rest = stripped;
        }
        if parts.is_empty() {
            rest.to_string()
        } else {
            format!("{}::{rest}", parts.join("::"))
        }
    } else {
        raw.to_string()
    }
}

/// Apply scope-aware aliases: an alias rewrites only paths whose
/// `from_module` equals the alias's defining module. First-segment textual
/// rewrite (`alias::Rest` -> `original::Rest`). Ambiguous bindings in the
/// same scope stay unresolved (fail-closed) with an `ambiguous-alias` marker.
fn apply_scoped_aliases(analysis: &mut SourceAnalysis) {
    // Group by (scope, alias) to detect same-scope ambiguity.
    let mut by_scope: std::collections::BTreeMap<(String, String), Vec<String>> =
        std::collections::BTreeMap::new();
    for entry in &analysis.scoped_aliases {
        by_scope
            .entry((entry.scope_module.clone(), entry.alias.clone()))
            .or_default()
            .push(entry.original.clone());
    }
    let mut ambiguous: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    for (key, originals) in &by_scope {
        let mut distinct = originals.clone();
        distinct.sort();
        distinct.dedup();
        if distinct.len() > 1 {
            ambiguous.insert(key.clone());
        }
    }
    // Deduplicate scoped entries for deterministic rewriting.
    let mut resolved: std::collections::BTreeMap<(String, String), String> =
        std::collections::BTreeMap::new();
    for entry in &analysis.scoped_aliases {
        let key = (entry.scope_module.clone(), entry.alias.clone());
        if ambiguous.contains(&key) {
            continue;
        }
        resolved
            .entry(key)
            .or_insert_with(|| entry.original.clone());
    }
    for (scope, alias) in &ambiguous {
        analysis.unresolved.push(UnresolvedUsage {
            file: PathBuf::from(scope.clone()),
            line: 0,
            reason: "ambiguous-alias".to_string(),
            detail: format!(
                "alias '{alias}' in module '{scope}' binds to multiple targets; uses left unresolved"
            ),
            module: Some(scope.clone()),
        });
    }
    let rewrite_scoped =
        |scope: &str,
         path: &mut String,
         resolved: &std::collections::BTreeMap<(String, String), String>| {
            let first: String = path.split("::").next().unwrap_or(path.as_str()).to_string();
            // Exact or prefix match on the first segment only.
            if let Some(original) = resolved.get(&(scope.to_string(), first.clone())) {
                if path.as_str() == first {
                    *path = original.clone();
                    return Some(first);
                } else if let Some(rest) = path.strip_prefix(&format!("{first}::")) {
                    let rest = rest.to_string();
                    *path = format!("{original}::{rest}");
                    return Some(first);
                }
            }
            None
        };
    // Call-site uses rewritten through an alias while the same module
    // holds a same-named value binding may resolve to the binding instead
    // (Rust value-namespace shadowing, which this engine does not model
    // per scope): kept rewritten (fail-closed for bans) AND flagged.
    let mut shadow_marks: std::collections::BTreeSet<(PathBuf, u32, String)> =
        std::collections::BTreeSet::new();
    for usage in &mut analysis.api_usages {
        let scope = usage.from_module.clone();
        if let Some(alias) = rewrite_scoped(&scope, &mut usage.path, &resolved) {
            // Type paths resolve through the type namespace, which value
            // bindings (`let`, parameters) cannot shadow; `use`-statement
            // evidence (column 0) lives at module scope where no value
            // binding exists. Only call sites can truly be shadowed.
            if usage.is_call
                && usage.column != 0
                && analysis
                    .local_bindings
                    .contains(&(scope.clone(), alias.clone()))
            {
                shadow_marks.insert((usage.file.clone(), usage.line, alias));
            }
        }
    }
    for (file, line, alias) in shadow_marks {
        let scope = analysis
            .api_usages
            .iter()
            .find(|usage| usage.file == file && usage.line == line)
            .map(|usage| usage.from_module.clone())
            .unwrap_or_default();
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "shadowed-alias".to_string(),
            detail: format!(
                "alias '{alias}' in module '{scope}' shares its name with a local value binding; call sites may resolve to the binding (approximate, fail-closed in strict mode)"
            ),
            module: Some(scope),
        });
    }
    for dep in &mut analysis.module_dependencies {
        // Glob-derived UNRESOLVED edges keep their written prefix; alias
        // rewriting still applies (the alias is orthogonal to the glob),
        // but re-export resolution below skips UNRESOLVED edges.
        rewrite_scoped(&dep.from_module.clone(), &mut dep.to_module, &resolved);
    }
    // Re-export targets are written paths too (`pub use bar::Thing` where
    // `bar` is a local alias): rewrite them through the same resolved map
    // so downstream resolution sees the true origin instead of a stale
    // alias (which would miss bans and misattribute layers). Ambiguous
    // aliases are absent from `resolved`, so their targets stay stale AND
    // carry the `ambiguous-alias` marker (fail-closed on both sides).
    for edge in &mut analysis.reexports {
        rewrite_scoped(&edge.exporting_module.clone(), &mut edge.target, &resolved);
    }
}

/// Attribute bare-relative re-export targets with the exporting crate head
/// (R5 #36, approved narrow scope: only this function + its call site).
///
/// `pub use leaf::Tool;` inside `fx::mid` (as in clap_builder
/// `pub use action::ArgAction;`) is an ordinary intra-crate path when
/// `fx::mid::leaf` exists in the discovered file layout: rewrite the target
/// (and the matching `Use`/`PubUse` dependency plus use-statement evidence)
/// to `fx::mid::leaf::Tool`. Proof comes only from discovered modules
/// (`exporting_module::head` or `from_module::head` is a module prefix);
/// declared externs, special roots (`crate`/`self`/`super`/`std`/`core`/
/// `alloc`/crate name), ambiguous aliases, and already-UNRESOLVED edges are
/// never rewritten. Unprovable heads stay headless so
/// `check_undeclared_externals` remains fail-closed (AA-RS-008, no dep
/// guessing, no full type resolution).
fn attribute_bare_reexport_targets(
    analysis: &mut SourceAnalysis,
    crate_name: &str,
    crate_dir: &Path,
) {
    let modules: std::collections::BTreeSet<&str> = analysis
        .modules
        .iter()
        .map(|module| module.path.as_str())
        .collect();
    let has_prefix = |prefix: &str| {
        modules
            .iter()
            .any(|module| *module == prefix || module.starts_with(&format!("{prefix}::")))
    };
    let declared = declared_extern_names(crate_dir);
    // Same-scope ambiguous aliases stay unresolved (fail-closed): never
    // attribute a head that is ambiguously aliased in that scope.
    let mut ambiguous: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    {
        let mut by_scope: std::collections::BTreeMap<(String, String), Vec<&str>> =
            std::collections::BTreeMap::new();
        for entry in &analysis.scoped_aliases {
            by_scope
                .entry((entry.scope_module.clone(), entry.alias.clone()))
                .or_default()
                .push(entry.original.as_str());
        }
        for (key, mut originals) in by_scope {
            originals.sort();
            originals.dedup();
            if originals.len() > 1 {
                ambiguous.insert(key);
            }
        }
    }
    let is_special = |head: &str| {
        head == crate_name || matches!(head, "crate" | "self" | "super" | "std" | "core" | "alloc")
    };
    let should_rewrite = |scope: &str, path: &str| -> bool {
        let head = path.split("::").next().unwrap_or("");
        if head.is_empty() {
            return false;
        }
        if is_special(head) || declared.contains(head) {
            return false;
        }
        if ambiguous.contains(&(scope.to_string(), head.to_string())) {
            return false;
        }
        // Already crate-headed (`fx::...`) needs no attribution.
        if path.starts_with(&format!("{crate_name}::")) {
            return false;
        }
        has_prefix(&format!("{scope}::{head}"))
    };
    for edge in &mut analysis.reexports {
        let scope = edge.exporting_module.clone();
        let target = edge.target.clone();
        if should_rewrite(&scope, &target) {
            edge.target = format!("{scope}::{target}");
        }
    }
    for dep in &mut analysis.module_dependencies {
        if matches!(dep.kind, ModuleDepKind::ModDeclaration) {
            continue;
        }
        if dep.precision != Precision::Confirmed {
            continue;
        }
        let scope = dep.from_module.clone();
        let path = dep.to_module.clone();
        if should_rewrite(&scope, &path) {
            dep.to_module = format!("{scope}::{path}");
        }
    }
    for usage in &mut analysis.api_usages {
        // Only use-statement evidence (column 0) mirrors dependencies;
        // real call/type paths are expression-scope and out of scope.
        if usage.column != 0 {
            continue;
        }
        let scope = usage.from_module.clone();
        let path = usage.path.clone();
        if should_rewrite(&scope, &path) {
            usage.path = format!("{scope}::{path}");
        }
    }
}

/// Outcome of following a `pub use` chain for one path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReexportResolution {
    /// Fully resolved (possibly after several hops) to a concrete target.
    Resolved(String),
    /// No re-export applies; keep the written path.
    Unmapped,
    /// Key maps to several distinct targets: fail-closed.
    Ambiguous,
    /// Chain revisits a node: fail-closed with a cycle marker.
    Cycle,
}

/// Resolve `pub use` re-exports transitively with a visited-set recursion
/// guard. Resolved origins are ADDED as extra `Use`/`PubUse` dependencies
/// (written path preserved for attribution). Ambiguous and cyclic chains
/// emit `ambiguous-reexport` / `reexport-cycle` markers and mark the use-site
/// dependency UNRESOLVED. Dependencies already UNRESOLVED (notably
/// external globs) are never upgraded to CONFIRMED here.
fn resolve_reexports(analysis: &mut SourceAnalysis) {
    // `exporting_module::exported_name` -> distinct normalized targets.
    let mut map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for edge in &analysis.reexports {
        let key = format!("{}::{}", edge.exporting_module, edge.exported_name);
        let targets = map.entry(key).or_default();
        if !targets.contains(&edge.target) {
            targets.push(edge.target.clone());
        }
    }
    for targets in map.values_mut() {
        targets.sort();
    }
    // Snapshot the pre-resolution dependency list: newly added resolved
    // edges must not themselves be re-resolved in this pass.
    let snapshot = analysis.module_dependencies.clone();
    let mut additions: Vec<ModuleDependency> = Vec::new();
    let mut ambiguous_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut cycle_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for dep in &snapshot {
        if matches!(dep.kind, ModuleDepKind::ModDeclaration) {
            continue;
        }
        // Fail-closed: never resolve an already-UNRESOLVED edge (external
        // globs stay UNRESOLVED; ambiguous edges stay ambiguous).
        if dep.precision == Precision::Unresolved {
            continue;
        }
        match resolve_one_path(&dep.to_module, &map) {
            ReexportResolution::Resolved(origin) if origin != dep.to_module => {
                additions.push(ModuleDependency {
                    from_module: dep.from_module.clone(),
                    to_module: origin,
                    file: dep.file.clone(),
                    line: dep.line,
                    kind: dep.kind.clone(),
                    precision: Precision::Confirmed,
                });
            }
            ReexportResolution::Ambiguous => {
                ambiguous_keys.insert(dep.to_module.clone());
            }
            ReexportResolution::Cycle => {
                cycle_keys.insert(dep.to_module.clone());
            }
            ReexportResolution::Resolved(_) | ReexportResolution::Unmapped => {}
        }
    }
    // Resolve API call/type paths through the same chains (banned-API sees
    // through re-exports). Unresolvable ones are left as written; markers
    // below cover the dependency side fail-closed.
    for usage in &mut analysis.api_usages {
        // `use`-statement evidence (column 0) mirrors dependencies and is
        // resolved via added edges; only rewrite real code references here
        // to avoid double-counting, but resolving both is harmless. We
        // resolve non-`use` paths plus keep `use` paths in sync when they
        // were CONFIRMED.
        if usage.column == 0 {
            continue;
        }
        match resolve_one_path(&usage.path, &map) {
            ReexportResolution::Resolved(origin) => {
                usage.path = origin;
            }
            ReexportResolution::Ambiguous => {
                ambiguous_keys.insert(usage.path.clone());
            }
            ReexportResolution::Cycle => {
                cycle_keys.insert(usage.path.clone());
            }
            ReexportResolution::Unmapped => {}
        }
    }
    // Also sync `use`-statement api_usages that mirror resolved deps.
    for usage in &mut analysis.api_usages {
        if usage.column != 0 {
            continue;
        }
        if let ReexportResolution::Resolved(origin) = resolve_one_path(&usage.path, &map) {
            // Only sync when a resolved edge was actually added for the same
            // (from_module, written path); ambiguous/cyclic stays as written.
            let written = usage.path.clone();
            let has_resolved = additions
                .iter()
                .any(|dep| dep.from_module == usage.from_module && dep.to_module == origin);
            let is_ambiguous_or_cycle =
                ambiguous_keys.contains(&written) || cycle_keys.contains(&written);
            if has_resolved && !is_ambiguous_or_cycle {
                usage.path = origin;
            }
        }
    }
    analysis.module_dependencies.extend(additions);
    // Mark ambiguous use sites UNRESOLVED (fail-closed, never clean).
    for key in &ambiguous_keys {
        for dep in &mut analysis.module_dependencies {
            if dep.to_module == *key && dep.precision == Precision::Confirmed {
                dep.precision = Precision::Unresolved;
            }
        }
    }
    for key in ambiguous_keys {
        // Emit one marker per ambiguous key (deduplicated, deterministic).
        let (file, line) = snapshot
            .iter()
            .find(|dep| dep.to_module == key)
            .map(|dep| (dep.file.clone(), dep.line))
            .unwrap_or_else(|| (PathBuf::from("."), 0));
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "ambiguous-reexport".to_string(),
            detail: format!("re-export '{key}' resolves to multiple targets; use left unresolved"),
            module: Some(key.clone()),
        });
    }
    // Mark cyclic use sites UNRESOLVED and emit cycle markers.
    for key in &cycle_keys {
        for dep in &mut analysis.module_dependencies {
            if dep.to_module == *key && dep.precision == Precision::Confirmed {
                dep.precision = Precision::Unresolved;
            }
        }
    }
    for key in cycle_keys {
        let (file, line) = snapshot
            .iter()
            .find(|dep| dep.to_module == key)
            .map(|dep| (dep.file.clone(), dep.line))
            .unwrap_or_else(|| (PathBuf::from("."), 0));
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "reexport-cycle".to_string(),
            detail: format!(
                "re-export chain for '{key}' is cyclic; resolution stopped (fail-closed)"
            ),
            module: Some(key.clone()),
        });
    }
}

/// Follow one path through `map` with longest-prefix matching and a
/// visited-set guard. `map` keys are `module::Name`; a path `M::Name::Rest`
/// resolves the prefix and reattaches `::Rest`.
fn resolve_one_path(
    path: &str,
    map: &std::collections::BTreeMap<String, Vec<String>>,
) -> ReexportResolution {
    let mut current = path.to_string();
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    visited.insert(current.clone());
    let mut progressed = false;
    // Bound iterations by map size + 1: terminates even on adversarial input.
    let bound = map.len().saturating_add(1).max(1);
    for _ in 0..bound {
        let Some((key, suffix)) = longest_reexport_prefix(&current, map) else {
            break;
        };
        let targets = &map[key];
        if targets.len() > 1 {
            return ReexportResolution::Ambiguous;
        }
        let next = if suffix.is_empty() {
            targets[0].clone()
        } else {
            format!("{}::{suffix}", targets[0])
        };
        if !visited.insert(next.clone()) {
            return ReexportResolution::Cycle;
        }
        current = next;
        progressed = true;
    }
    // If the step limit was exhausted without fixpoint, treat as a cycle
    // (fail-closed) rather than looping forever.
    if longest_reexport_prefix(&current, map).is_some() {
        return ReexportResolution::Cycle;
    }
    if progressed {
        ReexportResolution::Resolved(current)
    } else {
        ReexportResolution::Unmapped
    }
}

/// Longest `map` key that is a `::`-boundary prefix of `path`.
/// Returns the key and the trailing suffix (empty when exact match).
fn longest_reexport_prefix<'a>(
    path: &str,
    map: &'a std::collections::BTreeMap<String, Vec<String>>,
) -> Option<(&'a String, String)> {
    let mut best: Option<(&String, String)> = None;
    for key in map.keys() {
        if path == key.as_str() {
            if best.as_ref().is_none_or(|(prev, _)| key.len() > prev.len()) {
                best = Some((key, String::new()));
            }
        } else if let Some(suffix) = path.strip_prefix(&format!("{key}::")) {
            if best.as_ref().is_none_or(|(prev, _)| key.len() > prev.len()) {
                best = Some((key, suffix.to_string()));
            }
        }
    }
    best
}

/// Flag uses that may invisibly resolve through a glob re-export.
///
/// A `pub use <prefix>::*` in module `M` makes every `M::Name` use
/// potentially originate from `<prefix>` (unenumerable without name
/// resolution): the use-site dependency is downgraded to UNRESOLVED with a
/// `glob-reexport` marker unless a direct re-export edge covers the exact
/// name. Likewise, an internal glob-use of a module that itself re-exports
/// (glob or external direct) invisibly pulls those names in. Written paths
/// are preserved; only precision drops and markers are added.
fn check_glob_reexports(analysis: &mut SourceAnalysis) {
    if analysis.glob_reexports.is_empty() {
        return;
    }
    // Modules with at least one glob re-export (owned: the dep loop below
    // borrows `analysis` mutably, so no borrowed views may survive it).
    let mut glob_mods: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (module, _) in &analysis.glob_reexports {
        glob_mods.insert(module.clone());
    }
    // Modules with a direct re-export from an external crate
    // (`pub use std::...`): glob-using them pulls external names in.
    let mut external_reexport_mods: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for edge in &analysis.reexports {
        let module_crate = edge.exporting_module.split("::").next().unwrap_or("");
        let target_head = edge.target.split("::").next().unwrap_or("");
        if target_head != module_crate {
            external_reexport_mods.insert(edge.exporting_module.clone());
        }
    }
    // Exact direct re-export coverage: (module, first segment after it).
    let mut direct_names: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    for edge in &analysis.reexports {
        direct_names.insert((edge.exporting_module.clone(), edge.exported_name.clone()));
    }
    // A path is exposed when some proper `::`-prefix module of it glob-
    // re-exports without a direct edge covering the first segment after
    // that module. Non-glob prefixes are irrelevant.
    let exposed = |path: &str,
                   glob_mods: &std::collections::BTreeSet<String>,
                   direct_names: &std::collections::BTreeSet<(String, String)>| {
        let mut rest = path;
        while let Some(pos) = rest.rfind("::") {
            let module = &path[..pos];
            if glob_mods.contains(module) {
                let first = path[pos + 2..].split("::").next().unwrap_or("");
                if !direct_names.contains(&(module.to_string(), first.to_string())) {
                    return true;
                }
            }
            rest = &path[..pos];
        }
        false
    };
    // (file, line) witnesses for one marker each (deduplicated).
    let mut marks: std::collections::BTreeSet<(PathBuf, u32)> = std::collections::BTreeSet::new();
    // G1: `M::Name...` dependency edges exposed through a glob re-export.
    for dep in &mut analysis.module_dependencies {
        if dep.precision == Precision::Unresolved
            || matches!(dep.kind, ModuleDepKind::ModDeclaration)
        {
            continue;
        }
        if exposed(&dep.to_module.clone(), &glob_mods, &direct_names) {
            dep.precision = Precision::Unresolved;
            marks.insert((dep.file.clone(), dep.line));
        }
    }
    // G1 for call/type paths: compare on the `crate::`-normalized form
    // (call paths are recorded raw, never normalized).
    for usage in &analysis.api_usages {
        let normalized = normalize_use_path(&usage.from_module, &usage.path);
        if exposed(&normalized, &glob_mods, &direct_names) {
            marks.insert((usage.file.clone(), usage.line));
        }
    }
    // G2: internal glob-uses of a module that itself re-exports.
    let mut g2_marks: Vec<(PathBuf, u32)> = Vec::new();
    for glob_use in &analysis.glob_uses {
        if glob_mods.contains(&glob_use.target) || external_reexport_mods.contains(&glob_use.target)
        {
            g2_marks.push((glob_use.file.clone(), glob_use.line));
        }
    }
    for dep in &mut analysis.module_dependencies {
        if dep.precision != Precision::Unresolved
            && g2_marks
                .iter()
                .any(|(file, line)| *file == dep.file && *line == dep.line)
        {
            dep.precision = Precision::Unresolved;
        }
    }
    for mark in g2_marks {
        marks.insert(mark);
    }
    for (file, line) in marks {
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "glob-reexport".to_string(),
            detail: "use may resolve through a glob re-export; exact origin is unenumerable (fail-closed in strict mode)"
                .to_string(),
            module: None,
        });
    }
}

/// Flag `use` edges whose head crate is neither the current crate, a
/// well-known root (`crate`/`self`/`super`/`std`/`core`/`alloc`), nor a
/// dependency declared in the crate manifest. Such imports can neither
/// build nor be resolved; the written path alone must not read as clean.
///
/// The manifest is parsed best-effort (line-based section scan over all
/// `[*-dependencies]` tables, extern name = table key or table-form header
/// name): when the manifest is unreadable the declared set is empty, so
/// every external `use` is flagged fail-closed (markers, never silence).
fn check_undeclared_externals(analysis: &mut SourceAnalysis, crate_name: &str, crate_dir: &Path) {
    let declared = declared_extern_names(crate_dir);
    let mut marks: std::collections::BTreeSet<(PathBuf, u32, String)> =
        std::collections::BTreeSet::new();
    for dep in &analysis.module_dependencies {
        if dep.precision == Precision::Unresolved
            || matches!(dep.kind, ModuleDepKind::ModDeclaration)
        {
            continue;
        }
        let head = dep.to_module.split("::").next().unwrap_or("");
        if head == crate_name
            || matches!(head, "crate" | "self" | "super" | "std" | "core" | "alloc")
            || declared.contains(head)
        {
            continue;
        }
        marks.insert((dep.file.clone(), dep.line, head.to_string()));
    }
    for (file, line, head) in marks {
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "undeclared-external".to_string(),
            detail: format!(
                "use of external crate '{head}' which the manifest never declares; target is unresolvable (fail-closed in strict mode)"
            ),
            module: None,
        });
    }
}

/// Crate name declared by a table-form dependency section header, if any.
///
/// `section` is the lowercased `[...]` header without brackets
/// (`dependencies.my-dep`, `target.'cfg(unix)'.dependencies.foo`,
/// `workspace.dependencies.bar`). The last dotted component is the
/// dependency's extern name — Cargo's table-form spelling of the same key
/// an inline `[dependencies]` table would carry — unless it is a section
/// keyword (`dependencies`, `dev-dependencies`, `build-dependencies`,
/// `workspace`, `target`, `cfg(..)`), which names no crate. Anything that
/// cannot be a crate name (parentheses, spaces, operators from `cfg(..)`
/// expressions) is rejected the same way. `-` normalizes to `_` exactly
/// as Cargo does for extern names.
fn header_dep_name(section: &str) -> Option<String> {
    let last = section.split('.').map(str::trim).next_back().unwrap_or("");
    let name = last.trim().trim_matches('"').trim_matches('\'').trim();
    if name.is_empty() {
        return None;
    }
    let lower = name.to_lowercase();
    if matches!(
        lower.as_str(),
        "dependencies" | "dev-dependencies" | "build-dependencies" | "workspace" | "target"
    ) {
        return None;
    }
    if lower == "cfg" || lower.starts_with("cfg(") || lower.starts_with("cfg ") {
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(name.replace('-', "_"))
}

/// Best-effort extern names from the crate manifest: keys of every
/// `[*-dependencies]` table (`[dependencies]`, `[dev-dependencies]`,
/// `[target.*.dependencies]`, `[dependencies.name]`), where the key is the
/// name source code imports (renames via `package =` keep their key, and
/// `-` normalizes to `_` exactly as Cargo does for extern names).
/// Table-form headers (`[dependencies.name]`,
/// `[target.'cfg(..)'.dependencies.name]`, `[workspace.dependencies.name]`)
/// declare the trailing component directly. Workspace-inherited dependencies
/// (`foo.workspace = true`) resolve through the nearest ancestor manifest
/// with a `[workspace]` section (`[workspace.dependencies]`). Manifest
/// metadata keys (`package`, `version`, `features`, ...) are never extern
/// names. Returns an empty set when the manifest is unreadable, which
/// fail-closed flags every external `use` (see `check_undeclared_externals`).
fn declared_extern_names(crate_dir: &Path) -> std::collections::BTreeSet<String> {
    const META_KEYS: &[&str] = &[
        "package",
        "version",
        "features",
        "optional",
        "default-features",
        "default_features",
        "workspace",
        "path",
        "git",
        "branch",
        "tag",
        "rev",
        "registry",
        "index",
    ];
    fn collect(text: &str, workspace_only: bool, names: &mut std::collections::BTreeSet<String>) {
        let mut in_deps = false;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                let section = line
                    .trim_matches(|c| c == '[' || c == ']')
                    .trim()
                    .to_lowercase();
                let parts: Vec<&str> = section.split('.').map(str::trim).collect();
                in_deps = if workspace_only {
                    // Only `[workspace.dependencies]` (or its table form).
                    parts.first() == Some(&"workspace")
                        && parts.get(1).is_some_and(|second| {
                            matches!(
                                *second,
                                "dependencies" | "dev-dependencies" | "build-dependencies"
                            )
                        })
                } else {
                    parts.iter().any(|part| {
                        matches!(
                            *part,
                            "dependencies" | "dev-dependencies" | "build-dependencies"
                        )
                    })
                };
                // Table-form headers declare the dependency in the header
                // itself: `[dependencies.my-dep]` (with `version` inside),
                // `[target.'cfg(..)'.dependencies.foo]`, and
                // `[workspace.dependencies.bar]` carry no `name = ...` key
                // line, so without this the dep name is never inserted and
                // a real `use` of it misfires as `undeclared-external`.
                // The last dotted component is the crate name unless it is
                // a section keyword (`dependencies`, `workspace`, `target`,
                // `cfg(..)`, ...), which carries no crate.
                if in_deps {
                    if let Some(name) = header_dep_name(&section) {
                        names.insert(name);
                    }
                }
                continue;
            }
            if !in_deps {
                continue;
            }
            let line = match line.split_once('#') {
                Some((code, _)) => code.trim(),
                None => line,
            };
            let Some((key, _)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches('"').trim_matches('\'').trim();
            if key.is_empty() || META_KEYS.contains(&key.to_lowercase().as_str()) {
                continue;
            }
            names.insert(key.replace('-', "_"));
        }
    }
    let mut names = std::collections::BTreeSet::new();
    if let Ok(text) = std::fs::read_to_string(crate_dir.join("Cargo.toml")) {
        collect(&text, false, &mut names);
        // Workspace inheritance: the nearest ancestor manifest carrying a
        // `[workspace]` section declares `[workspace.dependencies]`.
        let mut ancestor = crate_dir.parent();
        while let Some(dir) = ancestor {
            if let Ok(ws_text) = std::fs::read_to_string(dir.join("Cargo.toml")) {
                if ws_text
                    .lines()
                    .any(|line| line.trim().to_lowercase().starts_with("[workspace"))
                {
                    collect(&ws_text, true, &mut names);
                    break;
                }
            }
            ancestor = dir.parent();
        }
    }
    names
}

/// Flag declared non-inline modules with no discovered file (and no
/// `#[path]` layout override, flagged separately as `path-attribute`).
/// A missing file means cfg-gated file selection or a broken layout:
/// either way the module body was not analyzed.
fn check_missing_module_files(analysis: &mut SourceAnalysis) {
    let discovered: std::collections::BTreeSet<&str> = analysis
        .modules
        .iter()
        .map(|module| module.path.as_str())
        .collect();
    let mut marks: std::collections::BTreeSet<(PathBuf, u32, String)> =
        std::collections::BTreeSet::new();
    for dep in &analysis.module_dependencies {
        if !matches!(dep.kind, ModuleDepKind::ModDeclaration) {
            continue;
        }
        if discovered.contains(dep.to_module.as_str())
            || analysis.path_attr_mods.contains(&dep.to_module)
        {
            continue;
        }
        marks.insert((dep.file.clone(), dep.line, dep.to_module.clone()));
    }
    for (file, line, module) in marks {
        analysis.unresolved.push(UnresolvedUsage {
            file,
            line,
            reason: "missing-module-file".to_string(),
            detail: format!(
                "module '{module}' is declared but no matching source file was found; its body was not analyzed (fail-closed in strict mode)"
            ),
            module: Some(module),
        });
    }
}

/// Collect value-namespace idents bound by a pattern (`let`, parameters):
/// plain idents and every ident inside tuple/struct/slice patterns.
/// `ref`/`mut` bindings count (they still shadow); `_` never binds.
fn collect_pat_idents(pat: &syn::Pat, out: &mut Vec<String>) {
    match pat {
        syn::Pat::Ident(ident) => {
            out.push(ident.ident.to_string());
        }
        syn::Pat::Tuple(tuple) => {
            for elem in &tuple.elems {
                collect_pat_idents(elem, out);
            }
        }
        syn::Pat::TupleStruct(tuple) => {
            for elem in &tuple.elems {
                collect_pat_idents(elem, out);
            }
        }
        syn::Pat::Struct(struct_pat) => {
            for field in &struct_pat.fields {
                collect_pat_idents(&field.pat, out);
            }
        }
        syn::Pat::Slice(slice) => {
            for elem in &slice.elems {
                collect_pat_idents(elem, out);
            }
        }
        syn::Pat::Reference(reference) => collect_pat_idents(&reference.pat, out),
        syn::Pat::Or(or) => {
            for case in &or.cases {
                collect_pat_idents(case, out);
            }
        }
        syn::Pat::Wild(_) | syn::Pat::Lit(_) | syn::Pat::Range(_) | syn::Pat::Path(_) => {}
        _ => {}
    }
}

/// Classify the program argument of `Command::new(..)`: only a string
/// literal yields a static name; every other expression (macro, variable,
/// call, reference) is dynamic. The command name is never inferred.
fn classify_program(expr: &syn::Expr) -> ProcessProgram {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) => ProcessProgram::Static(value.value()),
        _ => ProcessProgram::Dynamic,
    }
}

fn normalize_process_path(path: &str) -> &str {
    path.strip_prefix("::").unwrap_or(path)
}

fn is_process_command_new(path: &str) -> bool {
    matches!(
        path,
        "std::process::Command::new" | "tokio::process::Command::new"
    )
}

/// Resolve recorded `.new(..)` call sites against the alias/reexport-resolved
/// API paths and the module's plain `use` imports. A site is a process spawn
/// only when its resolved path is a `std`/`tokio` `Command::new`; its program
/// argument comes from the raw record (or `Dynamic`, fail-closed, if that
/// record is somehow absent).
fn collect_process_spawns(analysis: &mut SourceAnalysis) {
    // Plain imports (`use std::process::Command;`) bind a bare name without
    // creating an alias. Record leaf -> origin for process-related imports so
    // `Command::new` is resolved exactly like an explicit alias. Ambiguous
    // bindings are recorded as unresolved, never guessed.
    let mut bindings: std::collections::BTreeMap<
        (String, String),
        std::collections::BTreeSet<String>,
    > = std::collections::BTreeMap::new();
    for usage in &analysis.api_usages {
        if usage.is_call {
            continue;
        }
        let path = normalize_process_path(&usage.path);
        if !(path == "std::process"
            || path.starts_with("std::process::")
            || path == "tokio::process"
            || path.starts_with("tokio::process::"))
        {
            continue;
        }
        if let Some(leaf) = path.rsplit("::").next() {
            bindings
                .entry((usage.from_module.clone(), leaf.to_string()))
                .or_default()
                .insert(path.to_string());
        }
    }
    let resolve = |usage: &ApiUsage| -> ProcessPath {
        let path = normalize_process_path(&usage.path);
        if is_process_command_new(path) {
            return ProcessPath::Resolved(path.to_string());
        }
        let segments: Vec<&str> = path.split("::").collect();
        let scope = usage.from_module.as_str();
        // Anchor `crate`/`self`/`super` to real module paths before looking up
        // a binding: `super::Command::new` and `crate::p::Command::new` are
        // ordinary Rust, not a silent skip.
        let (mut base, mut index) = match segments.first().copied() {
            Some("crate") => (crate_root(scope).to_string(), 1),
            Some("self") => (scope.to_string(), 1),
            Some("super") => {
                let Some(parent) = parent_module(scope) else {
                    return ProcessPath::NotProcess;
                };
                (parent.to_string(), 1)
            }
            _ => (scope.to_string(), 0),
        };
        while index < segments.len() && segments[index] == "super" {
            let Some(parent) = parent_module(&base) else {
                return ProcessPath::NotProcess;
            };
            base = parent.to_string();
            index += 1;
        }
        for split in index..segments.len() {
            let module = if split == index {
                base.clone()
            } else {
                format!("{}::{}", base, segments[index..split].join("::"))
            };
            let Some(originals) = bindings.get(&(module, segments[split].to_string())) else {
                continue;
            };
            if originals.len() != 1 {
                return ProcessPath::Ambiguous(path.to_string());
            }
            let original = originals.iter().next().expect("one origin");
            let rest = &segments[split + 1..];
            let full = if rest.is_empty() {
                original.clone()
            } else {
                format!("{original}::{}", rest.join("::"))
            };
            return if is_process_command_new(&full) {
                ProcessPath::Resolved(full)
            } else {
                ProcessPath::NotProcess
            };
        }
        ProcessPath::NotProcess
    };
    let mut seen: std::collections::BTreeSet<(PathBuf, u32, u32)> =
        std::collections::BTreeSet::new();
    let mut spawns: Vec<ProcessSpawn> = Vec::new();
    for usage in &analysis.api_usages {
        if !usage.is_call {
            continue;
        }
        let (path, ambiguous) = match resolve(usage) {
            ProcessPath::Resolved(path) => (path, false),
            ProcessPath::Ambiguous(written) => (written, true),
            ProcessPath::NotProcess => continue,
        };
        // Re-export resolution can add a second entry at the same location;
        // one spawn site is reported once.
        if !seen.insert((usage.file.clone(), usage.line, usage.column)) {
            continue;
        }
        let program = analysis
            .raw_process_calls
            .iter()
            .find(|raw| {
                raw.file == usage.file && raw.line == usage.line && raw.column == usage.column
            })
            .map(|raw| raw.program.clone())
            .unwrap_or(ProcessProgram::Dynamic);
        spawns.push(ProcessSpawn {
            path,
            from_module: usage.from_module.clone(),
            file: usage.file.clone(),
            line: usage.line,
            column: usage.column,
            program,
            ambiguous,
        });
    }
    spawns.sort_by(|a, b| {
        (&a.file, a.line, a.column, &a.path).cmp(&(&b.file, b.line, b.column, &b.path))
    });
    analysis.process_spawns = spawns;
}

/// Outcome of resolving one call path to a process constructor.
enum ProcessPath {
    /// Pinned to `std`/`tokio` `Command::new`.
    Resolved(String),
    /// The name is bound to more than one process origin: unresolved.
    Ambiguous(String),
    /// Not a process constructor (or no binding for it).
    NotProcess,
}

fn crate_root(module: &str) -> &str {
    module.split("::").next().unwrap_or(module)
}

fn parent_module(module: &str) -> Option<&str> {
    module.rsplit_once("::").map(|(parent, _)| parent)
}

fn path_to_string(path: &syn::Path) -> String {
    path.segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn analyze_snippet(crate_name: &str, file_name: &str, code: &str) -> SourceAnalysis {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("aa-rs-test-{}-{id}", std::process::id()));
        let crate_dir = dir.join(crate_name);
        let src = crate_dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let mut file = std::fs::File::create(src.join(file_name)).unwrap();
        file.write_all(code.as_bytes()).unwrap();
        let analysis = analyze_crate_sources(crate_name, &crate_dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        analysis
    }

    #[test]
    fn detects_use_and_unsafe() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "use crate::inner::Thing;\nmod inner;\nunsafe fn f() {}\nfn g() { unsafe { let _ = 1; } }\n",
        );
        assert!(analysis
            .module_dependencies
            .iter()
            .any(|dep| dep.to_module == "demo::inner::Thing"));
        assert_eq!(analysis.unsafe_usages.len(), 2);
    }

    #[test]
    fn glob_is_unresolved_not_confirmed() {
        let analysis = analyze_snippet("demo", "lib.rs", "use foo::*;\n");
        assert!(analysis
            .module_dependencies
            .iter()
            .all(|dep| dep.precision == Precision::Unresolved));
        assert!(!analysis.unresolved.is_empty());
    }

    #[test]
    fn path_attribute_is_flagged() {
        let analysis = analyze_snippet("demo", "lib.rs", "#[path = \"other.rs\"]\nmod routed;\n");
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "path-attribute"),
            "{analysis:?}"
        );
    }

    #[test]
    fn super_at_crate_root_is_unresolved() {
        let analysis = analyze_snippet("demo", "lib.rs", "use super::thing;\n");
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "super-at-root"),
            "{analysis:?}"
        );
    }

    #[test]
    fn include_macro_is_flagged() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "pub const DATA: &str = include_str!(\"data.txt\");\ninclude!(\"gen.rs\");\n",
        );
        // `include!` (out-of-tree code) is flagged; benign `include_str!`
        // (embedded data, no module deps) is not.
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "include-macro"),
            "{analysis:?}"
        );
        assert_eq!(analysis.unresolved.len(), 1, "{analysis:?}");
    }

    #[test]
    fn process_command_detection_covers_tokio_and_never_guesses_program() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "fn f(p: &str) {
                let _ = tokio::process::Command::new(\"cdrdao\").output();
                let _ = std::process::Command::new(p).output();
                let _ = std::process::Command::new(concat!(\"toc\", \"2cue\")).output();
            }\n",
        );
        assert_eq!(analysis.process_spawns.len(), 3, "{analysis:?}");
        assert!(analysis.process_spawns.iter().any(|spawn| {
            spawn.path == "tokio::process::Command::new"
                && spawn.program == ProcessProgram::Static("cdrdao".to_string())
        }));
        assert!(analysis.process_spawns.iter().any(|spawn| {
            spawn.path == "std::process::Command::new" && spawn.program == ProcessProgram::Dynamic
        }));
        // A macro-built program name is dynamic, never expanded/guessed.
        assert_eq!(
            analysis
                .process_spawns
                .iter()
                .filter(|spawn| spawn.program == ProcessProgram::Dynamic)
                .count(),
            2,
            "{analysis:?}"
        );
    }

    #[test]
    fn process_command_plain_import_is_resolved_and_ambiguity_is_not_guessed() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "use std::process::Command;\nfn f() { let _ = Command::new(\"x\"); }\n",
        );
        assert_eq!(analysis.process_spawns.len(), 1, "{analysis:?}");
        assert_eq!(
            analysis.process_spawns[0].path,
            "std::process::Command::new"
        );
        assert_eq!(
            analysis.process_spawns[0].program,
            ProcessProgram::Static("x".to_string())
        );

        // Two different `Command` origins visible in one scope: ambiguous,
        // so the site is reported unresolved instead of guessed or dropped.
        // (Function-scoped import shadows the root one; valid Rust.)
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "use std::process::Command;\nfn f() { use tokio::process::Command; let _ = Command::new(\"x\"); }\n",
        );
        assert_eq!(analysis.process_spawns.len(), 1, "{analysis:?}");
        assert!(analysis.process_spawns[0].ambiguous, "{analysis:?}");
        assert_eq!(analysis.process_spawns[0].path, "Command::new");
        assert_eq!(
            analysis.process_spawns[0].program,
            ProcessProgram::Static("x".to_string())
        );
    }

    #[test]
    fn process_command_alias_and_leading_colon_are_resolved() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "fn f() {\n    use std::process::Command as Cmd;\n    let _ = Cmd::new(\"x\");\n    let _ = ::std::process::Command::new(\"y\");\n}\n",
        );
        let paths: Vec<&str> = analysis
            .process_spawns
            .iter()
            .map(|spawn| spawn.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec!["std::process::Command::new", "std::process::Command::new"],
            "{analysis:?}"
        );
        assert!(analysis.process_spawns.iter().all(|spawn| !spawn.ambiguous));
    }

    #[test]
    fn process_command_cross_module_paths_are_resolved() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "use std::process::Command;\nmod inner { fn g() { let _ = super::Command::new(\"x\"); } }\nmod p { use std::process::Command; pub fn h() { let _ = crate::p::Command::new(\"y\"); } }\n",
        );
        let paths: Vec<&str> = analysis
            .process_spawns
            .iter()
            .map(|spawn| spawn.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec!["std::process::Command::new", "std::process::Command::new"],
            "{analysis:?}"
        );
    }

    #[test]
    fn comment_use_is_not_detected() {
        let analysis = analyze_snippet("demo", "lib.rs", "// use evil::backdoor;\nfn f() {}\n");
        assert!(analysis.module_dependencies.is_empty());
    }

    // F1 (MERGE_BLOCKER): `#[cfg]` on fine-grained nodes must emit a
    // cfg-gated marker while inner usages are still analyzed.
    #[test]
    fn impl_method_cfg_is_flagged_but_analyzed() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "struct S;\nimpl S {\n    #[cfg(feature = \"x\")]\n    fn gated(&self) {\n        foo();\n    }\n}\nfn foo() {}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
        assert!(
            analysis.api_usages.iter().any(|usage| usage.path == "foo"),
            "{analysis:?}"
        );
    }

    #[test]
    fn trait_method_cfg_is_flagged_but_analyzed() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "trait T {\n    #[cfg(feature = \"x\")]\n    fn gated(&self) {\n        foo();\n    }\n}\nfn foo() {}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
        assert!(
            analysis.api_usages.iter().any(|usage| usage.path == "foo"),
            "{analysis:?}"
        );
    }

    #[test]
    fn struct_field_cfg_is_flagged() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "struct S {\n    #[cfg(feature = \"x\")]\n    gated: u32,\n    plain: u32,\n}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
    }

    #[test]
    fn enum_variant_cfg_is_flagged() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "enum E {\n    #[cfg(feature = \"x\")]\n    Gated,\n    Plain,\n}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
    }

    #[test]
    fn foreign_item_cfg_is_flagged() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "extern \"C\" {\n    #[cfg(feature = \"x\")]\n    fn ext_fn();\n}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
    }

    #[test]
    fn stmt_cfg_is_flagged_but_analyzed() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "fn f() {\n    #[cfg(feature = \"x\")]\n    let value = foo();\n}\nfn foo() -> u32 { 0 }\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
        assert!(
            analysis.api_usages.iter().any(|usage| usage.path == "foo"),
            "{analysis:?}"
        );
    }

    #[test]
    fn stmt_expr_cfg_is_flagged_but_analyzed() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "fn f() {\n    #[cfg(feature = \"x\")]\n    foo();\n}\nfn foo() {}\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
        assert!(
            analysis.api_usages.iter().any(|usage| usage.path == "foo"),
            "{analysis:?}"
        );
    }

    // F2: a plain `#[cfg_attr(..., derive(..))]` is not gating and must not
    // emit a cfg-gated marker; only `#[cfg]` and gating `#[cfg_attr]`
    // payloads (granted `cfg`, nested `cfg_attr`, `path`, unknown) flag.
    #[test]
    fn plain_cfg_attr_derive_is_not_cfg_gated() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "#[cfg_attr(feature = \"x\", derive(Debug))]\nstruct S {\n    plain: u32,\n}\n",
        );
        assert!(
            !analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
    }

    #[test]
    fn cfg_attr_path_still_flags_cfg_gated() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "#[cfg_attr(feature = \"x\", path = \"other.rs\")]\nmod routed;\n",
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "path-attribute"),
            "{analysis:?}"
        );
    }

    // F3: `cfg_attr` path detection is token-level (`path` ident followed by
    // `=` punct), not substring matching: `my_path = ...` is not layout.
    #[test]
    fn cfg_attr_path_substring_is_not_layout() {
        let analysis = analyze_snippet(
            "demo",
            "lib.rs",
            "#[cfg_attr(feature = \"x\", my_path = \"other.rs\")]\nmod routed;\n",
        );
        assert!(
            !analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "path-attribute"),
            "{analysis:?}"
        );
        assert!(
            !analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "cfg-gated"),
            "{analysis:?}"
        );
    }

    /// Build a crate dir with the given manifest text and source files, run
    /// the real analysis, and return it. Unique per call so parallel tests
    /// never share a directory.
    fn analyze_crate_files(
        crate_name: &str,
        manifest: Option<&str>,
        files: &[(&str, &str)],
    ) -> SourceAnalysis {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("aa-rs-files-{id}-{}", std::process::id()));
        let crate_dir = dir.join(crate_name);
        std::fs::create_dir_all(crate_dir.join("src")).unwrap();
        if let Some(manifest) = manifest {
            std::fs::write(crate_dir.join("Cargo.toml"), manifest).unwrap();
        }
        for (name, code) in files {
            std::fs::write(crate_dir.join("src").join(name), code).unwrap();
        }
        let analysis = analyze_crate_sources(crate_name, &crate_dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        analysis
    }

    // F1 (MERGE_BLOCKER): a declared non-inline `mod` with no discovered
    // file must be a non-clean failure (`missing-module-file` marker), never
    // silent. The sibling positive pins the fix the other way: a declared
    // `mod` WITH its file stays silent (no false positive from the
    // declaration-vs-discovery split).
    #[test]
    fn missing_module_file_is_flagged_never_silent() {
        let analysis = analyze_crate_files("demo", None, &[("lib.rs", "mod foo;\n")]);
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "missing-module-file"
                    && item.detail.contains("demo::foo")),
            "{analysis:?}"
        );
    }

    #[test]
    fn present_module_file_stays_silent() {
        let analysis = analyze_crate_files(
            "demo",
            None,
            &[("lib.rs", "mod foo;\n"), ("foo.rs", "pub fn f() {}\n")],
        );
        assert!(
            !analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "missing-module-file"),
            "{analysis:?}"
        );
    }

    // F2 (MERGE_BLOCKER): table-form dependency headers declare the dep in
    // the header itself. Every form below must land in the declared set
    // (no false `undeclared-external`), while bare section keywords must
    // never become crate names. Inline `key = value` rows keep working.
    #[test]
    fn table_form_headers_declare_extern_names() {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("aa-rs-manifest-{id}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Inline-table coverage (pre-existing behavior, must keep working).
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\ninline_dep = \"1\"\n",
        )
        .unwrap();
        let names = declared_extern_names(&dir);
        assert!(names.contains("inline_dep"), "{names:?}");
        // `[dependencies.my-dep]` with `version` inside: the header names
        // the crate (`-` normalizes to `_` as Cargo does).
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [dependencies.my-dep]\nversion = \"1\"\n",
        )
        .unwrap();
        let names = declared_extern_names(&dir);
        assert!(names.contains("my_dep"), "{names:?}");
        assert!(!names.contains("version"), "{names:?}");
        // `[target.'cfg(..)'.dependencies.foo]`: the trailing component is
        // the crate; `cfg(..)` and `target` are keywords, never crates.
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [target.'cfg(unix)'.dependencies.tdep]\nversion = \"1\"\n",
        )
        .unwrap();
        let names = declared_extern_names(&dir);
        assert!(names.contains("tdep"), "{names:?}");
        assert!(!names.contains("target"), "{names:?}");
        // Bare dependency tables declare nothing by themselves.
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n\
             [target.cfg(unix).dependencies]\n[tdep2]\n",
        )
        .unwrap();
        let names = declared_extern_names(&dir);
        assert!(!names.contains("dependencies"), "{names:?}");
        assert!(!names.contains("target"), "{names:?}");
        assert!(!names.contains("cfg(unix)"), "{names:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn workspace_table_form_declares_extern_name() {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("aa-rs-workspace-{id}-{}", std::process::id()));
        let member = dir.join("member");
        std::fs::create_dir_all(&member).unwrap();
        // `[workspace.dependencies.wdep]` table form in the workspace root.
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"member\"]\n\n\
             [workspace.dependencies]\nwdep_inline = \"1\"\n\n\
             [workspace.dependencies.wdep_table]\nversion = \"1\"\n",
        )
        .unwrap();
        std::fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let names = declared_extern_names(&member);
        assert!(names.contains("wdep_inline"), "{names:?}");
        assert!(names.contains("wdep_table"), "{names:?}");
        assert!(!names.contains("workspace"), "{names:?}");
        assert!(!names.contains("dependencies"), "{names:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn table_form_dep_use_is_not_undeclared_external() {
        let manifest = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
            [dependencies.my-dep]\nversion = \"1\"\n\n\
            [target.'cfg(unix)'.dependencies.tdep]\nversion = \"1\"\n";
        let analysis = analyze_crate_files(
            "demo",
            Some(manifest),
            &[(
                "lib.rs",
                "use my_dep::thing;\nuse tdep::other;\nuse phantom_dep::gadget;\n",
            )],
        );
        // Table-form deps are declared: no false positive ...
        assert!(
            !analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "undeclared-external"
                    && (item.detail.contains("my_dep") || item.detail.contains("'tdep'"))),
            "{analysis:?}"
        );
        // ... while a genuinely undeclared crate still fails closed.
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "undeclared-external"
                    && item.detail.contains("phantom_dep")),
            "{analysis:?}"
        );
    }

    // F3 (MERGE_BLOCKER): an unreadable manifest is fail-closed. The
    // declared set is empty, so every external `use` gets an
    // `undeclared-external` marker (never silence). A directory in place of
    // the manifest deterministically exercises the same `read_to_string`
    // failure branch as a permission-denied file, on every user (including
    // root, for whom `chmod 000` stays readable) and platform.
    #[test]
    fn unreadable_manifest_is_fail_closed_not_silent() {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("aa-rs-unreadable-{id}-{}", std::process::id()));
        let crate_dir = dir.join("demo");
        std::fs::create_dir_all(crate_dir.join("src")).unwrap();
        // Unreadable manifest: a directory fails `read_to_string` exactly
        // like a permission-denied file.
        std::fs::create_dir(crate_dir.join("Cargo.toml")).unwrap();
        std::fs::write(
            crate_dir.join("src").join("lib.rs"),
            "use phantom_dep::gadget;\n",
        )
        .unwrap();
        assert!(
            std::fs::read_to_string(crate_dir.join("Cargo.toml")).is_err(),
            "precondition: the manifest stand-in must not be readable as a file"
        );
        let analysis = analyze_crate_sources("demo", &crate_dir).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(
            analysis
                .unresolved
                .iter()
                .any(|item| item.reason == "undeclared-external"
                    && item.detail.contains("phantom_dep")),
            "unreadable manifest must flag externals, never stay silent: {analysis:?}"
        );
    }
}
