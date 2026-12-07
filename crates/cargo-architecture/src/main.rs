//! `cargo-architecture`: Cargo subcommand for architecture contract checks.
//!
//! - exit 0: verification succeeded
//! - exit 1: architecture violations found
//! - exit 2: configuration or analysis error (incl. strict-mode gaps)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use architecture_analyzer::cargo_graph::build_crate_graph;
use architecture_analyzer::diagnostic::Severity;
use architecture_analyzer::output::{render_human, render_json};
use architecture_analyzer::rules::{self, AnalysisInput};
use architecture_analyzer::rust_analysis::analyze_crate_sources;
use architecture_analyzer::Contract;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Format {
    Human,
    Json,
}

#[derive(Parser, Debug)]
#[command(
    name = "cargo-architecture",
    version,
    about = "Architecture-as-Code contract checks for Rust workspaces"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
    /// Path to a workspace/Crate Cargo.toml.
    #[arg(long, global = true)]
    manifest_path: Option<PathBuf>,
    /// Path to the architecture contract file.
    #[arg(long, global = true)]
    contract: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Write a starter contract next to the workspace manifest.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Check the workspace against the contract.
    Check {
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
        #[arg(long, default_value_t = false)]
        strict: bool,
    },
    /// Explain the contract: layers, rules, and classification of crates.
    Explain {
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
    },
    /// Print the crate dependency graph (edges + transitive closure).
    Graph {
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
    },
}

fn main() -> ExitCode {
    // Invoked as `cargo architecture ...`: cargo forwards `architecture` as
    // argv[1], so strip it for clap.
    let mut args: Vec<String> = std::env::args().collect();
    if args
        .get(1)
        .map(|arg| arg == "architecture")
        .unwrap_or(false)
    {
        args.remove(1);
    }
    let cli = Cli::parse_from(args);
    match run(cli) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Commands::Init { force } => cmd_init(&cli, force),
        Commands::Check { format, strict } => cmd_check(&cli, format, strict),
        Commands::Explain { format } => cmd_explain(&cli, format),
        Commands::Graph { format } => cmd_graph(&cli, format),
    }
}

fn default_manifest() -> PathBuf {
    PathBuf::from("Cargo.toml")
}

fn default_contract(manifest: &Path) -> PathBuf {
    manifest
        .parent()
        .map(|parent| parent.join("architecture.contract.json"))
        .unwrap_or_else(|| PathBuf::from("architecture.contract.json"))
}

fn resolve_manifest(cli: &Cli) -> PathBuf {
    cli.manifest_path.clone().unwrap_or_else(default_manifest)
}

fn resolve_contract(cli: &Cli, manifest: &Path) -> PathBuf {
    cli.contract
        .clone()
        .unwrap_or_else(|| default_contract(manifest))
}

fn cmd_init(cli: &Cli, force: bool) -> Result<ExitCode, String> {
    let manifest = resolve_manifest(cli);
    let contract_path = resolve_contract(cli, &manifest);
    // `init` is a file-writing primitive: an explicitly passed `--contract`
    // outside the manifest directory is refused unless `--force` confirms
    // the operator really means that location.
    if cli.contract.is_some() && !force {
        let manifest_dir = manifest.parent().map(|parent| parent.to_path_buf());
        let contract_dir = contract_path.parent().map(|parent| parent.to_path_buf());
        // Compare normalized forms so `./`-prefixed spellings of the same
        // directory are not treated as different locations.
        let same_dir = match (manifest_dir, contract_dir) {
            (Some(a), Some(b)) => {
                architecture_analyzer::normalize_path(&a)
                    == architecture_analyzer::normalize_path(&b)
            }
            (None, None) => true,
            _ => false,
        };
        if !same_dir {
            return Err(format!(
                "refusing to write outside the manifest directory: {} (use --force to confirm)",
                contract_path.display()
            ));
        }
    }
    if contract_path.exists() && !force {
        return Err(format!(
            "contract file already exists: {} (use --force to overwrite)",
            contract_path.display()
        ));
    }
    let template = serde_json::json!({
        "schema_version": 1,
        "layers": [
            {"name": "contract", "crates": ["architecture-contract"], "description": "Architecture contract model; depends on nothing."},
            {"name": "analyzer", "crates": ["architecture-analyzer"], "description": "Analysis engine; may depend on contract."},
            {"name": "cli", "crates": ["cargo-architecture"], "description": "CLI only; must not contain analysis logic."}
        ],
        "rules": {
            "allow": [
                {"from": "cli", "to": "analyzer"},
                {"from": "analyzer", "to": "contract"}
            ],
            "deny": [
                {"from": "contract", "to": "analyzer", "reason": "Contract layer must stay dependency-free."},
                {"from": "contract", "to": "cli"},
                {"from": "analyzer", "to": "cli", "reason": "Analysis logic must not depend on the CLI."}
            ],
            "banned_apis": [],
            "denied_external_crates": [],
            "unsafe_policy": {"mode": "warn"}
        },
        "unclassified": {"mode": "warn"}
    });
    if let Some(parent) = contract_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| {
                format!("cannot create directory {}: {source}", parent.display())
            })?;
        }
    }
    std::fs::write(
        &contract_path,
        serde_json::to_string_pretty(&template).unwrap() + "\n",
    )
    .map_err(|source| {
        format!(
            "cannot write contract file {}: {source}",
            contract_path.display()
        )
    })?;
    println!("wrote {}", contract_path.display());
    Ok(ExitCode::SUCCESS)
}

struct Loaded {
    contract: Contract,
    manifest: PathBuf,
}

fn load(cli: &Cli) -> Result<Loaded, String> {
    let manifest = resolve_manifest(cli);
    if !manifest.exists() {
        return Err(format!(
            "manifest not found: {} (use --manifest-path)",
            manifest.display()
        ));
    }
    let contract_path = resolve_contract(cli, &manifest);
    let contract = Contract::from_file(&contract_path).map_err(|source| {
        format!(
            "invalid contract file {}: {source}",
            contract_path.display()
        )
    })?;
    Ok(Loaded { contract, manifest })
}

fn analyze(
    loaded: &Loaded,
    strict: bool,
) -> Result<Vec<architecture_analyzer::diagnostic::Diagnostic>, String> {
    let graph = build_crate_graph(&loaded.manifest)
        .map_err(|source| format!("cargo metadata failed: {source}"))?;
    let manifest_parent = loaded
        .manifest
        .parent()
        .map(|parent| parent.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    // Normalize (absolute + lexical `..` resolution) so `rel()` can strip
    // this prefix from the absolute paths cargo metadata reports.
    let workspace_root = architecture_analyzer::normalize_path(&manifest_parent);
    let mut sources = BTreeMap::new();
    for node in graph.nodes.values().filter(|node| node.is_workspace_member) {
        let crate_dir = node
            .manifest_path
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| workspace_root.clone());
        let analysis = analyze_crate_sources(&node.name, &crate_dir)
            .map_err(|source| format!("source analysis failed: {source}"))?;
        sources.insert(node.name.clone(), analysis);
    }
    let input = AnalysisInput {
        contract: &loaded.contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &workspace_root,
        strict,
    };
    Ok(rules::check(&input))
}

fn emit(format: Format, diagnostics: &[architecture_analyzer::diagnostic::Diagnostic]) {
    match format {
        Format::Human => print!("{}", render_human(diagnostics)),
        Format::Json => println!("{}", render_json(diagnostics)),
    }
}

fn cmd_check(cli: &Cli, format: Format, strict: bool) -> Result<ExitCode, String> {
    let loaded = load(cli)?;
    let diagnostics = analyze(&loaded, strict)?;
    emit(format, &diagnostics);
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        // Strict-mode analysis gaps are analysis errors (exit 2); plain
        // violations are exit 1.
        let has_gap = diagnostics.iter().any(|diagnostic| {
            diagnostic.rule_id == rules::RULE_UNRESOLVED && diagnostic.severity == Severity::Error
        });
        Ok(ExitCode::from(if has_gap && strict { 2 } else { 1 }))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn cmd_explain(cli: &Cli, format: Format) -> Result<ExitCode, String> {
    let loaded = load(cli)?;
    let contract = &loaded.contract;
    match format {
        Format::Human => {
            println!(
                "contract schema_version {} ({} layer(s))",
                contract.schema_version,
                contract.layers.len()
            );
            for layer in &contract.layers {
                println!(
                    "layer {}: crates=[{}] modules=[{}]",
                    layer.name,
                    layer.crates.join(", "),
                    layer.modules.join(", ")
                );
            }
            for rule in &contract.rules.allow {
                println!("allow {} -> {}", rule.from, rule.to);
            }
            for rule in &contract.rules.deny {
                println!("deny {} -> {}", rule.from, rule.to);
            }
            for api in &contract.rules.banned_apis {
                println!("banned API {}", api.path);
            }
            println!("unsafe: {}", contract.rules.unsafe_policy.mode);
            println!("unclassified: {}", contract.unclassified.mode);
        }
        Format::Json => {
            println!("{}", serde_json::to_string_pretty(contract).unwrap());
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_graph(cli: &Cli, format: Format) -> Result<ExitCode, String> {
    let loaded = load(cli)?;
    let graph = build_crate_graph(&loaded.manifest)
        .map_err(|source| format!("cargo metadata failed: {source}"))?;
    match format {
        Format::Human => {
            for edge in &graph.edges {
                println!(
                    "{} -> {} ({:?}{})",
                    edge.from_crate,
                    edge.to_package,
                    edge.kind,
                    if edge.optional { ", optional" } else { "" },
                );
            }
        }
        Format::Json => {
            let edges: Vec<serde_json::Value> = graph
                .edges
                .iter()
                .map(|edge| {
                    serde_json::json!({
                        "from": edge.from_crate,
                        "to": edge.to_package,
                        "extern_name": edge.to_extern_name,
                        "kind": format!("{:?}", edge.kind).to_lowercase(),
                        "optional": edge.optional,
                        "target_specific": edge.target_specific,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&edges).unwrap());
        }
    }
    Ok(ExitCode::SUCCESS)
}
