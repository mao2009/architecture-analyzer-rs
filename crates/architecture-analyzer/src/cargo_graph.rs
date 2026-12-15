//! Crate-level dependency graph built on `cargo_metadata`.
//!
//! Direct vs transitive dependencies are distinguished: lint rules apply to
//! direct edges declared in each member's `Cargo.toml`. Transitive closure is
//! available for `graph` output.
//!
//! Identity (R4 lane A, issue #30 closing #22): nodes are keyed to prevent a
//! same-named non-member from hiding a member. Members keep the lib-name key
//! (`nodes.get(lib)` still resolves the canonical member, preserving
//! `drift`/`rules` lookups); colliding externals are keyed by `PackageId`
//! string (never equal to a lib name, unique per package), and additional
//! members sharing one lib name use `lib#package` keys. Every lib-name
//! collision is recorded in `identity_conflicts` for fail-closed
//! `AA-RS-008` reporting (never clean, strict exit 2).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CargoGraphError {
    #[error("cargo metadata failed for {manifest}: {source}")]
    Metadata {
        manifest: String,
        #[source]
        source: cargo_metadata::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum DependencyKind {
    Normal,
    Dev,
    Build,
}

#[derive(Debug, Clone)]
pub struct CrateNode {
    pub name: String,
    pub package_name: String,
    pub manifest_path: PathBuf,
    pub is_workspace_member: bool,
    pub is_external: bool,
}

#[derive(Debug, Clone)]
pub struct DependencyEdge {
    /// Extern crate name as seen in source (`use foo::...`), after rename.
    pub from_crate: String,
    pub to_extern_name: String,
    pub to_package: String,
    pub kind: DependencyKind,
    pub optional: bool,
    pub target_specific: bool,
    /// Cargo feature list requested for this edge (`features = [...]`).
    /// Recorded as declared; feature unification across the workspace is
    /// not modeled (fail-closed: gating effects are out of scope).
    pub features: Vec<String>,
}

/// One lib target name shared by multiple packages (R4 lane A).
///
/// `packages` are sorted package names sharing `lib_name`; `member_involved`
/// is true when any of them is a workspace member. Presence in
/// `CrateGraph::identity_conflicts` always yields `AA-RS-008` (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityConflict {
    pub lib_name: String,
    pub packages: Vec<String>,
    pub member_involved: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CrateGraph {
    /// Node key: lib name for collision-free packages and for the canonical
    /// (first sorted) member of each collided lib; `PackageId` string for
    /// collided externals; `lib#package` for extra members sharing one lib.
    /// `nodes.get(lib)` therefore still resolves the canonical member.
    pub nodes: BTreeMap<String, CrateNode>,
    pub edges: Vec<DependencyEdge>,
    /// Transitive closure (from_crate -> reachable package names), best effort.
    pub transitive: BTreeMap<String, BTreeSet<String>>,
    /// Lib-name collisions (sorted by lib name). Empty for collision-free
    /// graphs, so manually constructed test graphs see no new findings.
    pub identity_conflicts: Vec<IdentityConflict>,
}

impl CrateGraph {
    pub fn direct_dependencies(&self, from: &str) -> Vec<&DependencyEdge> {
        self.edges
            .iter()
            .filter(|edge| edge.from_crate == from)
            .collect()
    }

    /// Resolve a dependency's package name to its lib target name via
    /// PackageId-aware node identity (R5 AA-R5-03).
    ///
    /// `DependencyEdge::to_package` is the Cargo package name (display and
    /// contract-fill unchanged); layer classification must use the lib
    /// target name (what `use` paths and `layers[].crates` name). Nodes
    /// already carry both (`package_name` + lib `name`) with collision-safe
    /// keys (R4 #22 preserved: members keep the lib key, collided externals
    /// use `PackageId`, extra members use `lib#package`), so this lookup is
    /// the PackageId-or-equivalent internal ID: it distinguishes same-lib
    /// different-package nodes by package name without guessing.
    ///
    /// Returns `None` when unknown or ambiguous (no node, or same package
    /// name maps to distinct libs across versions/sources): callers
    /// fail-closed by falling back to the package name (treated as external,
    /// never as clean internal). No gratuitous multi-version errors: same
    /// package name with one lib (even across versions) resolves normally.
    pub fn lib_for_package(&self, package_name: &str) -> Option<String> {
        let mut libs: BTreeSet<&str> = BTreeSet::new();
        for node in self.nodes.values() {
            if node.package_name == package_name {
                libs.insert(node.name.as_str());
            }
        }
        if libs.len() == 1 {
            libs.iter().next().map(|lib| (*lib).to_string())
        } else {
            None
        }
    }
}

pub fn build_crate_graph(manifest_path: &Path) -> Result<CrateGraph, CargoGraphError> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .manifest_path(manifest_path)
        .exec()
        .map_err(|source| CargoGraphError::Metadata {
            manifest: manifest_path.display().to_string(),
            source,
        })?;

    let workspace_members: BTreeSet<cargo_metadata::PackageId> =
        metadata.workspace_members.iter().cloned().collect();
    let mut graph = CrateGraph::default();

    fn lib_name_of(package: &cargo_metadata::Package) -> String {
        package
            .targets
            .iter()
            .find(|target| target.kind.iter().any(|kind| kind == "lib"))
            .or_else(|| package.targets.first())
            .map(|target| target.name.replace('-', "_"))
            .unwrap_or_else(|| package.name.replace('-', "_"))
    }

    // Group packages by lib target name to detect shadowing collisions.
    // BTreeMap iteration is sorted, so conflict order is deterministic.
    let mut by_lib: BTreeMap<String, Vec<&cargo_metadata::Package>> = BTreeMap::new();
    for package in &metadata.packages {
        by_lib
            .entry(lib_name_of(package))
            .or_default()
            .push(package);
    }
    // Exact lib name per PackageId (duplicate package names with different
    // versions stay distinct here; the old package-name-keyed map could not).
    let id_to_lib: BTreeMap<cargo_metadata::PackageId, String> = metadata
        .packages
        .iter()
        .map(|package| (package.id.clone(), lib_name_of(package)))
        .collect();

    for (lib, mut packages) in by_lib {
        // Deterministic winner: sorted by (package name, PackageId string).
        packages.sort_by(|a, b| {
            (a.name.as_str(), a.id.to_string()).cmp(&(b.name.as_str(), b.id.to_string()))
        });
        // Fail-closed conflict emission (deterministic): distinct package names
        // sharing one lib always collide; a member sharing its lib with any
        // other package (even same package name, different version/source) is
        // still ambiguous. Version-only duplicates of one external package
        // (e.g. `syn` 2 + 3, same name, no member) stay silent so everyday
        // transitive duplication does not fail strict gates.
        if packages.len() > 1 {
            let mut names: Vec<String> = packages.iter().map(|p| p.name.clone()).collect();
            names.sort();
            names.dedup();
            let member_involved = packages.iter().any(|p| workspace_members.contains(&p.id));
            if names.len() > 1 || (member_involved && packages.len() > 1) {
                graph.identity_conflicts.push(IdentityConflict {
                    lib_name: lib.clone(),
                    packages: names,
                    member_involved,
                });
            }
        }
        if packages.len() == 1 {
            let package = packages[0];
            let is_member = workspace_members.contains(&package.id);
            graph.nodes.insert(
                lib.clone(),
                CrateNode {
                    name: lib,
                    package_name: package.name.clone(),
                    manifest_path: package.manifest_path.clone().into_std_path_buf(),
                    is_workspace_member: is_member,
                    is_external: !is_member,
                },
            );
            continue;
        }
        // Collision: members keep lib-name resolvability (first sorted member
        // is canonical under the plain lib key so `nodes.get(lib)` still hits
        // a member); every other node gets a key that can never equal a lib
        // name (`#` / `://` never appear in lib target names).
        let mut members: Vec<&&cargo_metadata::Package> = packages
            .iter()
            .filter(|p| workspace_members.contains(&p.id))
            .collect();
        members.sort_by(|a, b| {
            (a.name.as_str(), a.id.to_string()).cmp(&(b.name.as_str(), b.id.to_string()))
        });
        let mut externals: Vec<&&cargo_metadata::Package> = packages
            .iter()
            .filter(|p| !workspace_members.contains(&p.id))
            .collect();
        externals.sort_by(|a, b| {
            (a.name.as_str(), a.id.to_string()).cmp(&(b.name.as_str(), b.id.to_string()))
        });
        for (index, package) in members.iter().enumerate() {
            let key = if index == 0 {
                lib.clone()
            } else {
                let candidate = format!("{}#{}", lib, package.name);
                if graph.nodes.contains_key(&candidate) {
                    package.id.to_string()
                } else {
                    candidate
                }
            };
            graph.nodes.insert(
                key,
                CrateNode {
                    name: lib.clone(),
                    package_name: package.name.clone(),
                    manifest_path: package.manifest_path.clone().into_std_path_buf(),
                    is_workspace_member: true,
                    is_external: false,
                },
            );
        }
        for package in externals {
            // PackageId string is unique per package and never equals a lib
            // name, so a same-named non-member can never hide the member.
            let key = package.id.to_string();
            graph.nodes.insert(
                key,
                CrateNode {
                    name: lib.clone(),
                    package_name: package.name.clone(),
                    manifest_path: package.manifest_path.clone().into_std_path_buf(),
                    is_workspace_member: false,
                    is_external: true,
                },
            );
        }
    }

    for package in &metadata.packages {
        if !workspace_members.contains(&package.id) {
            continue;
        }
        let from_lib = id_to_lib
            .get(&package.id)
            .cloned()
            .unwrap_or_else(|| lib_name_of(package));
        for dependency in &package.dependencies {
            let kind = match dependency.kind {
                cargo_metadata::DependencyKind::Normal => DependencyKind::Normal,
                cargo_metadata::DependencyKind::Development => DependencyKind::Dev,
                cargo_metadata::DependencyKind::Build => DependencyKind::Build,
                _ => continue,
            };
            let extern_name = dependency
                .rename
                .clone()
                .unwrap_or_else(|| dependency.name.replace('-', "_"));
            let mut features = dependency.features.clone();
            features.sort();
            graph.edges.push(DependencyEdge {
                from_crate: from_lib.clone(),
                to_extern_name: extern_name,
                to_package: dependency.name.clone(),
                kind,
                optional: dependency.optional,
                target_specific: dependency.target.is_some(),
                features,
            });
        }
    }

    // Transitive closure from resolve graph (best effort; missing resolve => empty).
    // Adjacency merges deps for collided lib names (BTreeSet, deterministic)
    // instead of last-writer-wins so shadowing never silently drops edges.
    if let Some(resolve) = metadata.resolve {
        let mut adjacency: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for node in &resolve.nodes {
            if let Some(from) = id_to_lib.get(&node.id) {
                let entry = adjacency.entry(from.clone()).or_default();
                for dep in &node.deps {
                    if let Some(to) = id_to_lib.get(&dep.pkg) {
                        entry.insert(to.clone());
                    }
                }
            }
        }
        // BFS per workspace-member lib (deduped: extra members sharing one
        // lib name close over the same lib once).
        let member_libs: BTreeSet<String> = graph
            .nodes
            .values()
            .filter(|node| node.is_workspace_member)
            .map(|node| node.name.clone())
            .collect();
        for from in member_libs {
            let mut visited = BTreeSet::new();
            let mut stack: Vec<String> = adjacency
                .get(&from)
                .iter()
                .flat_map(|set| set.iter().cloned())
                .collect();
            while let Some(next) = stack.pop() {
                if next == from || !visited.insert(next.clone()) {
                    continue;
                }
                if let Some(more) = adjacency.get(&next) {
                    stack.extend(more.iter().cloned());
                }
            }
            graph.transitive.insert(from, visited);
        }
    }

    graph.edges.sort_by(|a, b| {
        (
            &a.from_crate,
            &a.to_package,
            &a.kind,
            &a.to_extern_name,
            &a.features,
        )
            .cmp(&(
                &b.from_crate,
                &b.to_package,
                &b.kind,
                &b.to_extern_name,
                &b.features,
            ))
    });
    Ok(graph)
}
