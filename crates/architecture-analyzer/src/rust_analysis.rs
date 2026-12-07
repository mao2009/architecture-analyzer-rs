//! Rust source analysis built on `syn` (Stable Rust, no regex parsing).
//!
//! Scope: `mod` / `use` / `pub use` declarations, inline vs file modules,
//! `#[path]` attributes, `crate::` / `self::` / `super::` prefixes, aliases,
//! use-trees, call/type paths, `unsafe` items, visibility.
//!
//! Explicit non-goals (recorded as `UnresolvedUsage`, never as "clean"):
//! name resolution across re-exports, glob-import targets, trait methods,
//! macro expansion / proc macros, `include!`, build.rs-generated code, `cfg`
//! / feature-gated branches.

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
}

#[derive(Debug, Clone, Default)]
pub struct SourceAnalysis {
    /// Crate name -> discovered modules (`crate_name::a::b`).
    pub modules: Vec<DiscoveredModule>,
    pub module_dependencies: Vec<ModuleDependency>,
    pub api_usages: Vec<ApiUsage>,
    pub unsafe_usages: Vec<UnsafeUsage>,
    pub unresolved: Vec<UnresolvedUsage>,
    /// `use original as alias` renames seen anywhere in the crate, applied
    /// textually to call/type paths (`alias::Item` -> `original::Item`).
    /// First-segment textual rewrite; shadowing across scopes is not modeled.
    pub aliases: std::collections::BTreeMap<String, String>,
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

    // Resolve `use x as y` aliases textually across recorded paths so that
    // banned-API and module rules see through renames.
    for (alias, original) in analysis.aliases.clone() {
        let rewrite = |path: &mut String| {
            if path == &alias {
                *path = original.clone();
            } else if let Some(rest) = path.strip_prefix(&format!("{alias}::")) {
                *path = format!("{original}::{rest}");
            }
        };
        for usage in &mut analysis.api_usages {
            rewrite(&mut usage.path);
        }
        for dep in &mut analysis.module_dependencies {
            rewrite(&mut dep.to_module);
        }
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

    /// Record a `#[cfg]` / layout-affecting `#[cfg_attr]` gate (fail-closed)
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
            });
        } else if !is_benign_macro(name) {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "macro-expansion".to_string(),
                detail: format!(
                    "macro invocation `{name}!` is not expanded; dependencies inside are unresolved"
                ),
            });
        }
    }
}

fn line_of(span: proc_macro2::Span) -> (u32, u32) {
    (span.start().line as u32, span.start().column as u32)
}

/// True for a single gating attribute: `#[cfg(..)]` always gates, while
/// `#[cfg_attr(..)]` only gates when it is layout-affecting (carries a
/// `path = ..` assignment). A plain `#[cfg_attr(..., derive(..))]` merely
/// enables helpers and is not gating.
fn is_cfg_gate_attr(attr: &syn::Attribute) -> bool {
    if attr.path().is_ident("cfg") {
        return true;
    }
    if attr.path().is_ident("cfg_attr") {
        return cfg_attr_has_path_assign(attr);
    }
    false
}

/// True if any attribute gates compilation (see [`is_cfg_gate_attr`]): the
/// node is conditionally compiled, so gating is not resolved (fail-closed
/// marker) while the node is still analyzed as written.
fn has_cfg_gate(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(is_cfg_gate_attr)
}

/// Token-level scan of a token stream for the identifier `path` immediately
/// followed by an `=` punct (recursing into delimited groups). Substring
/// matching is wrong here: `my_path = ..` or a string literal containing
/// `path =` must not count as a layout override.
fn tokens_have_path_assign(tokens: &proc_macro2::TokenStream) -> bool {
    let mut iter = tokens.clone().into_iter().peekable();
    while let Some(token) = iter.next() {
        match token {
            proc_macro2::TokenTree::Ident(ident) => {
                if ident == "path" {
                    if let Some(proc_macro2::TokenTree::Punct(punct)) = iter.peek() {
                        if punct.as_char() == '=' {
                            return true;
                        }
                    }
                }
            }
            proc_macro2::TokenTree::Group(group) => {
                if tokens_have_path_assign(&group.stream()) {
                    return true;
                }
            }
            proc_macro2::TokenTree::Punct(_) | proc_macro2::TokenTree::Literal(_) => {}
        }
    }
    false
}

/// True for `#[cfg_attr(.., path = "..")]` (token-level `path =` detection).
/// The `cfg_attr` condition itself is not evaluated; a `path =` assignment
/// inside `cfg_attr` is treated as a non-standard layout override.
fn cfg_attr_has_path_assign(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg_attr") {
        return false;
    }
    match &attr.meta {
        syn::Meta::List(list) => tokens_have_path_assign(&list.tokens),
        _ => false,
    }
}

/// True for `#[path = ".."]` or `#[cfg_attr(.., path = "..")]` (best-effort).
/// The `cfg_attr` condition itself is not evaluated; a token-level `path =`
/// inside `cfg_attr` is treated as a non-standard layout override.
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
            });
        }
        syn::visit::visit_file(self, node);
    }

    fn visit_item(&mut self, node: &syn::Item) {
        // `#[cfg]` / layout-affecting `#[cfg_attr]` on any item: record the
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
            from_module: parent,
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
            });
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
            self.analysis.modules.push(DiscoveredModule {
                path: child,
                file: self.file.clone(),
                is_inline: false,
            });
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
            });
        }
        let mut is_glob = false;
        let mut paths = Vec::new();
        let mut glob_prefixes = Vec::new();
        collect_use_paths(
            &node.tree,
            String::new(),
            &mut paths,
            &mut is_glob,
            &mut glob_prefixes,
            &mut self.analysis.aliases,
        );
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
            });
        }
        if is_glob && !internal_glob {
            self.analysis.unresolved.push(UnresolvedUsage {
                file: self.file.clone(),
                line,
                reason: "glob-import".to_string(),
                detail: "use of `*` glob import; exact targets are unresolved".to_string(),
            });
        }
        // `use` trees are fully handled above; do not recurse into them as
        // expression paths.
    }

    fn visit_expr_call(&mut self, node: &syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref() {
            let text = path_to_string(&path.path);
            let (line, column) = line_of(path.path.span());
            let from_module = self.current_module();
            self.analysis.api_usages.push(ApiUsage {
                path: text,
                from_module,
                file: self.file.clone(),
                line,
                column,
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
        syn::visit::visit_item_fn(self, node);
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

fn collect_use_paths(
    tree: &syn::UseTree,
    prefix: String,
    out: &mut Vec<String>,
    is_glob: &mut bool,
    glob_prefixes: &mut Vec<String>,
    aliases: &mut std::collections::BTreeMap<String, String>,
) {
    match tree {
        syn::UseTree::Path(path) => {
            let next = if prefix.is_empty() {
                path.ident.to_string()
            } else {
                format!("{prefix}::{}", path.ident)
            };
            collect_use_paths(&path.tree, next, out, is_glob, glob_prefixes, aliases);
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
            // remember the rename so call sites through `bar` resolve to `foo`.
            let original = if prefix.is_empty() {
                rename.ident.to_string()
            } else {
                format!("{prefix}::{}", rename.ident)
            };
            aliases.insert(rename.rename.to_string(), original.clone());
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
                collect_use_paths(item, prefix.clone(), out, is_glob, glob_prefixes, aliases);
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
    // emit a cfg-gated marker; only `#[cfg]` and layout-affecting
    // `#[cfg_attr(..., path = ...)]` flag.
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
}
