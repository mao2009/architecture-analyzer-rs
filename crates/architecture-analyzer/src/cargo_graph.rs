//! Crate-level dependency graph built on `cargo_metadata`.
//!
//! Direct vs transitive dependencies are distinguished: lint rules apply to
//! direct edges declared in each member's `Cargo.toml`. Transitive closure is
//! available for `graph` output.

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

#[derive(Debug, Clone, Default)]
pub struct CrateGraph {
    pub nodes: BTreeMap<String, CrateNode>,
    pub edges: Vec<DependencyEdge>,
    /// Transitive closure (from_crate -> reachable package names), best effort.
    pub transitive: BTreeMap<String, BTreeSet<String>>,
}

impl CrateGraph {
    pub fn direct_dependencies(&self, from: &str) -> Vec<&DependencyEdge> {
        self.edges
            .iter()
            .filter(|edge| edge.from_crate == from)
            .collect()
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

    for package in &metadata.packages {
        let is_member = workspace_members.contains(&package.id);
        let lib_or_bin_name = package
            .targets
            .iter()
            .find(|target| target.kind.iter().any(|kind| kind == "lib"))
            .or_else(|| package.targets.first())
            .map(|target| target.name.replace('-', "_"))
            .unwrap_or_else(|| package.name.replace('-', "_"));
        graph.nodes.insert(
            lib_or_bin_name.clone(),
            CrateNode {
                name: lib_or_bin_name,
                package_name: package.name.clone(),
                manifest_path: package.manifest_path.clone().into_std_path_buf(),
                is_workspace_member: is_member,
                is_external: !is_member,
            },
        );
    }

    // Map package name -> lib name for edge targets.
    let package_to_lib: BTreeMap<&str, String> = metadata
        .packages
        .iter()
        .map(|package| {
            let lib = package
                .targets
                .iter()
                .find(|target| target.kind.iter().any(|kind| kind == "lib"))
                .or_else(|| package.targets.first())
                .map(|target| target.name.replace('-', "_"))
                .unwrap_or_else(|| package.name.replace('-', "_"));
            (package.name.as_str(), lib)
        })
        .collect();

    for package in &metadata.packages {
        if !workspace_members.contains(&package.id) {
            continue;
        }
        let from_lib = package_to_lib
            .get(package.name.as_str())
            .cloned()
            .unwrap_or_else(|| package.name.replace('-', "_"));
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
        let _ = &package_to_lib;
    }

    // Transitive closure from resolve graph (best effort; missing resolve => empty).
    if let Some(resolve) = metadata.resolve {
        let mut adjacency: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let id_to_lib: BTreeMap<&cargo_metadata::PackageId, String> = metadata
            .packages
            .iter()
            .map(|package| {
                (
                    &package.id,
                    package_to_lib
                        .get(package.name.as_str())
                        .cloned()
                        .unwrap_or_else(|| package.name.replace('-', "_")),
                )
            })
            .collect();
        for node in &resolve.nodes {
            if let Some(from) = id_to_lib.get(&node.id) {
                let deps: Vec<String> = node
                    .deps
                    .iter()
                    .filter_map(|dep| id_to_lib.get(&dep.pkg).cloned())
                    .collect();
                adjacency.insert(from.clone(), deps);
            }
        }
        // BFS per workspace member.
        for from in graph
            .nodes
            .values()
            .filter(|node| node.is_workspace_member)
            .map(|node| node.name.clone())
            .collect::<Vec<_>>()
        {
            let mut visited = BTreeSet::new();
            let mut stack: Vec<String> = adjacency.get(&from).cloned().unwrap_or_default();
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
