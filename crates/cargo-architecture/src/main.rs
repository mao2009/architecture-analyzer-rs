//! `cargo-architecture`: Cargo subcommand for architecture contract checks.
//!
//! - exit 0: verification succeeded
//! - exit 1: architecture violations found
//! - exit 2: configuration or analysis error (incl. strict-mode gaps)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use architecture_analyzer::cargo_graph::build_crate_graph;
use architecture_analyzer::diagnostic::{Diagnostic, Severity};
use architecture_analyzer::output::{render_human, render_json};
use architecture_analyzer::report::{self, CheckResult, HeadEvidence, ReportInput, State, Status};
use architecture_analyzer::rules::{self, AnalysisInput};
use architecture_analyzer::rust_analysis::analyze_crate_sources;
use architecture_analyzer::Contract;
use clap::{Parser, Subcommand, ValueEnum};

/// Tool identity recorded in the common result envelope.
const TOOL_NAME: &str = "cargo-architecture";

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Format {
    Human,
    Json,
    Sarif,
    /// Common analyzer result envelope (additive; legacy formats unchanged).
    JsonReport,
}

/// Output format for `trace-diff`.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum TraceFormat {
    Human,
    Json,
}

/// Comparison domain for `trace-diff`.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum TraceDomainArg {
    All,
    Xbus,
    Arm,
    Mmio,
}

impl From<TraceDomainArg> for architecture_analyzer::trace::Domain {
    fn from(value: TraceDomainArg) -> Self {
        match value {
            TraceDomainArg::All => Self::All,
            TraceDomainArg::Xbus => Self::Xbus,
            TraceDomainArg::Arm => Self::Arm,
            TraceDomainArg::Mmio => Self::Mmio,
        }
    }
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
        /// Revision to record as HEAD evidence (defaults to HEAD). Only the
        /// `json-report` envelope and `--metrics-out` expose it.
        #[arg(long)]
        head: Option<String>,
        /// Append one JSONL adoption-metrics record per run to this file.
        /// Local file only; off by default.
        #[arg(long)]
        metrics_out: Option<PathBuf>,
        /// Compare coverage against a stored coverage object (or a previous
        /// json-report). Only valid with `--format json-report`; new
        /// unresolved records are reported and fail the ratchet.
        #[arg(long)]
        coverage_baseline: Option<PathBuf>,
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
    /// Diff a candidate contract against a trusted baseline (tamper-evidence, AA-RS-013).
    Diff {
        /// Trusted (protected) contract file.
        #[arg(long)]
        trusted: PathBuf,
        /// Candidate contract file under review.
        #[arg(long)]
        candidate: PathBuf,
        #[arg(long, value_enum, default_value = "human")]
        format: Format,
        #[arg(long, default_value_t = false)]
        strict: bool,
    },
    /// Compare two normalized trace JSONL files and report the first semantic divergence.
    TraceDiff {
        /// Left (baseline) trace.
        #[arg(long)]
        left: PathBuf,
        /// Right (candidate) trace.
        #[arg(long)]
        right: PathBuf,
        #[arg(long, value_enum, default_value = "xbus")]
        domain: TraceDomainArg,
        #[arg(long, value_enum, default_value = "human")]
        format: TraceFormat,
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
        Commands::Check {
            format,
            strict,
            ref head,
            ref metrics_out,
            ref coverage_baseline,
        } => cmd_check(
            &cli,
            format,
            strict,
            head.clone(),
            metrics_out.clone(),
            coverage_baseline.clone(),
        ),
        Commands::Explain { format } => cmd_explain(&cli, format),
        Commands::Graph { format } => cmd_graph(&cli, format),
        Commands::Diff {
            trusted,
            candidate,
            format,
            strict,
        } => cmd_diff(&trusted, &candidate, format, strict),
        Commands::TraceDiff {
            left,
            right,
            domain,
            format,
        } => cmd_trace_diff(&left, &right, domain.into(), format),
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

/// Starter contract document for `init`, built with explicit `Map`
/// inserts instead of `serde_json::json!` (see `cmd_init`). Behavior is
/// identical to the previous macro form: same keys, values, and nesting.
fn init_template() -> serde_json::Value {
    fn layer(name: &str, krate: &str, description: &str) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        map.insert(
            "name".to_string(),
            serde_json::Value::String(name.to_string()),
        );
        map.insert(
            "crates".to_string(),
            serde_json::Value::Array(vec![serde_json::Value::String(krate.to_string())]),
        );
        map.insert(
            "description".to_string(),
            serde_json::Value::String(description.to_string()),
        );
        serde_json::Value::Object(map)
    }
    fn edge(from: &str, to: &str, reason: Option<&str>) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        map.insert(
            "from".to_string(),
            serde_json::Value::String(from.to_string()),
        );
        map.insert("to".to_string(), serde_json::Value::String(to.to_string()));
        if let Some(reason) = reason {
            map.insert(
                "reason".to_string(),
                serde_json::Value::String(reason.to_string()),
            );
        }
        serde_json::Value::Object(map)
    }
    fn mode(value: &str) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        map.insert(
            "mode".to_string(),
            serde_json::Value::String(value.to_string()),
        );
        serde_json::Value::Object(map)
    }
    let mut rules = serde_json::Map::new();
    rules.insert(
        "allow".to_string(),
        serde_json::Value::Array(vec![
            edge("cli", "analyzer", None),
            edge("analyzer", "contract", None),
        ]),
    );
    rules.insert(
        "deny".to_string(),
        serde_json::Value::Array(vec![
            edge(
                "contract",
                "analyzer",
                Some("Contract layer must stay dependency-free."),
            ),
            edge("contract", "cli", None),
            edge(
                "analyzer",
                "cli",
                Some("Analysis logic must not depend on the CLI."),
            ),
        ]),
    );
    rules.insert(
        "banned_apis".to_string(),
        serde_json::Value::Array(Vec::new()),
    );
    rules.insert(
        "denied_external_crates".to_string(),
        serde_json::Value::Array(Vec::new()),
    );
    rules.insert("unsafe_policy".to_string(), mode("warn"));
    let mut template = serde_json::Map::new();
    template.insert("schema_version".to_string(), serde_json::Value::from(1));
    template.insert(
        "layers".to_string(),
        serde_json::Value::Array(vec![
            layer(
                "contract",
                "architecture-contract",
                "Architecture contract model; depends on nothing.",
            ),
            layer(
                "analyzer",
                "architecture-analyzer",
                "Analysis engine; may depend on contract.",
            ),
            layer(
                "cli",
                "cargo-architecture",
                "CLI only; must not contain analysis logic.",
            ),
        ]),
    );
    template.insert("rules".to_string(), serde_json::Value::Object(rules));
    template.insert("unclassified".to_string(), mode("warn"));
    serde_json::Value::Object(template)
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
    // Built with explicit `Map` inserts (no `json!` macro) so the CLI's
    // own sources stay free of macro-expansion gaps the analyzer reports
    // as AA-RS-008 under `--strict`. The emitted document is identical to
    // the previous `json!` form (same keys, values, and nesting; object
    // key order is normalized by `serde_json::Map` either way).
    let template = init_template();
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
    contract_path: PathBuf,
    /// Lowercase hex SHA-256 of the exact contract file bytes loaded.
    contract_digest: String,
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
    let (contract, contract_digest) =
        Contract::from_file_with_digest(&contract_path).map_err(|source| {
            format!(
                "invalid contract file {}: {source}",
                contract_path.display()
            )
        })?;
    Ok(Loaded {
        contract,
        manifest,
        contract_path,
        contract_digest,
    })
}

/// R4 lane A (member iteration): merge a same-lib member analysis into the
/// accumulated one. Extends every collection and re-sorts the ordered vecs so
/// the merged result stays deterministic; final diagnostics are sorted by
/// `rules::check` regardless, so merge order cannot affect output bytes.
fn merge_source_analysis(
    into: &mut architecture_analyzer::rust_analysis::SourceAnalysis,
    from: architecture_analyzer::rust_analysis::SourceAnalysis,
) {
    into.modules.extend(from.modules);
    into.module_dependencies.extend(from.module_dependencies);
    into.api_usages.extend(from.api_usages);
    into.unsafe_usages.extend(from.unsafe_usages);
    into.unresolved.extend(from.unresolved);
    into.process_spawns.extend(from.process_spawns);
    into.raw_process_calls.extend(from.raw_process_calls);
    for (alias, original) in from.aliases {
        into.aliases.entry(alias).or_insert(original);
    }
    into.scoped_aliases.extend(from.scoped_aliases);
    into.reexports.extend(from.reexports);
    for item in from.glob_reexports {
        into.glob_reexports.insert(item);
    }
    into.glob_uses.extend(from.glob_uses);
    for item in from.path_attr_mods {
        into.path_attr_mods.insert(item);
    }
    for item in from.local_bindings {
        into.local_bindings.insert(item);
    }
    {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        into.modules
            .retain(|module| seen.insert(module.path.clone()));
        into.modules.sort_by(|a, b| a.path.cmp(&b.path));
    }
    into.module_dependencies.sort_by(|a, b| {
        (&a.from_module, &a.to_module, &a.file, a.line).cmp(&(
            &b.from_module,
            &b.to_module,
            &b.file,
            b.line,
        ))
    });
    into.api_usages.sort_by(|a, b| {
        (
            &a.from_module,
            &a.path,
            &a.file,
            a.line,
            a.column,
            a.is_call,
        )
            .cmp(&(
                &b.from_module,
                &b.path,
                &b.file,
                b.line,
                b.column,
                b.is_call,
            ))
    });
    into.unsafe_usages.sort_by(|a, b| {
        (&a.file, a.line, format!("{:?}", a.kind)).cmp(&(&b.file, b.line, format!("{:?}", b.kind)))
    });
    into.unresolved.sort_by(|a, b| {
        (&a.file, a.line, &a.reason, &a.detail).cmp(&(&b.file, b.line, &b.reason, &b.detail))
    });
    into.process_spawns.sort_by(|a, b| {
        (&a.file, a.line, a.column, &a.path).cmp(&(&b.file, b.line, b.column, &b.path))
    });
    into.raw_process_calls
        .sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
    into.scoped_aliases.sort_by(|a, b| {
        (&a.scope_module, &a.alias, &a.original).cmp(&(&b.scope_module, &b.alias, &b.original))
    });
    into.reexports.sort_by(|a, b| {
        (&a.exporting_module, &a.exported_name, &a.target).cmp(&(
            &b.exporting_module,
            &b.exported_name,
            &b.target,
        ))
    });
    into.glob_uses.sort_by(|a, b| {
        (&a.from_module, &a.target, &a.file, a.line).cmp(&(
            &b.from_module,
            &b.target,
            &b.file,
            b.line,
        ))
    });
}

struct AnalysisRun {
    diagnostics: Vec<Diagnostic>,
    coverage: report::Coverage,
    /// Absolute paths of every source file the analysis actually read.
    analyzed_files: std::collections::BTreeSet<PathBuf>,
}

fn analyze(loaded: &Loaded, strict: bool) -> Result<AnalysisRun, String> {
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
    let mut sources: BTreeMap<String, architecture_analyzer::rust_analysis::SourceAnalysis> =
        BTreeMap::new();
    // R4 lane A (member iteration): every member node is analyzed, even when
    // several members share one lib name. Same-lib analyses merge (extend +
    // re-sort) instead of last-writer-wins so no member is ever hidden; the
    // lib-name collision itself is reported as AA-RS-008 by
    // `rules::check_graph_identity` (fail-closed, never clean).
    for node in graph.nodes.values().filter(|node| node.is_workspace_member) {
        let crate_dir = node
            .manifest_path
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| workspace_root.clone());
        let analysis = analyze_crate_sources(&node.name, &crate_dir)
            .map_err(|source| format!("source analysis failed: {source}"))?;
        if let Some(existing) = sources.get_mut(&node.name) {
            merge_source_analysis(existing, analysis);
        } else {
            sources.insert(node.name.clone(), analysis);
        }
    }
    let input = AnalysisInput {
        contract: &loaded.contract,
        graph: &graph,
        sources: &sources,
        workspace_root: &workspace_root,
        strict,
    };
    let diagnostics = rules::check(&input);
    let coverage = report::CoverageInput {
        contract: &loaded.contract,
        graph: &graph,
        sources: &sources,
        diagnostics: &diagnostics,
    }
    .aggregate();
    let analyzed_files = report::analyzed_files(&sources);
    Ok(AnalysisRun {
        diagnostics,
        coverage,
        analyzed_files,
    })
}

fn emit(format: Format, diagnostics: &[architecture_analyzer::diagnostic::Diagnostic]) {
    match format {
        Format::Human => print!("{}", render_human(diagnostics)),
        Format::Json => println!("{}", render_json(diagnostics)),
        Format::Sarif => println!("{}", render_sarif(diagnostics)),
        Format::JsonReport => {
            unreachable!("json-report is rendered by `cmd_check`")
        }
    }
}

/// SARIF `ruleDescriptors`, generated from the canonical registry in
/// `architecture_analyzer::diagnostic::RULE_REGISTRY` (R3 lane B) so
/// descriptors can never drift from the engine. Titles/descriptions mirror
/// the implemented checks; no new detection behavior is implied.
///
/// Built with explicit `Map` inserts (no `json!` macro) so the CLI's own
/// sources stay free of macro-expansion gaps the analyzer reports as
/// AA-RS-008 under `--strict`.
fn sarif_string(value: &str) -> serde_json::Value {
    serde_json::Value::String(value.to_string())
}

fn sarif_text_object(text: &str) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("text".to_string(), sarif_string(text));
    serde_json::Value::Object(map)
}

fn sarif_rule_descriptors() -> Vec<serde_json::Value> {
    architecture_analyzer::diagnostic::RULE_REGISTRY
        .iter()
        .map(|rule_info| {
            let mut rule = serde_json::Map::new();
            rule.insert("id".to_string(), sarif_string(rule_info.id));
            rule.insert("name".to_string(), sarif_string(rule_info.title));
            rule.insert(
                "shortDescription".to_string(),
                sarif_text_object(rule_info.description),
            );
            let level = match rule_info.default_severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Note => "note",
            };
            let mut config = serde_json::Map::new();
            config.insert("level".to_string(), sarif_string(level));
            rule.insert(
                "defaultConfiguration".to_string(),
                serde_json::Value::Object(config),
            );
            rule.insert(
                "helpUri".to_string(),
                sarif_string("https://github.com/mao2009/architecture-analyzer-rs#rules"),
            );
            serde_json::Value::Object(rule)
        })
        .collect()
}

/// Render diagnostics as SARIF 2.1.0 (deterministic key and item order).
///
/// Exit codes are unchanged: the caller still maps errors to exit 1 and
/// strict-mode gaps to exit 2. Unanalyzable inputs surface as AA-RS-008
/// results here, never as an empty (clean) run.
fn render_sarif(diagnostics: &[architecture_analyzer::diagnostic::Diagnostic]) -> String {
    let mut ordered = diagnostics.to_vec();
    architecture_analyzer::diagnostic::sort_diagnostics(&mut ordered);
    let results: Vec<serde_json::Value> = ordered
        .iter()
        .map(|diagnostic| {
            let level = match diagnostic.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Note => "note",
            };
            let mut result = serde_json::Map::new();
            result.insert(
                "ruleId".to_string(),
                serde_json::Value::String(diagnostic.rule_id.clone()),
            );
            result.insert(
                "level".to_string(),
                serde_json::Value::String(level.to_string()),
            );
            result.insert(
                "message".to_string(),
                sarif_text_object(&diagnostic.message),
            );
            if let Some(file) = &diagnostic.file {
                let mut region = serde_json::Map::new();
                if let Some(line) = diagnostic.line {
                    region.insert("startLine".to_string(), serde_json::Value::from(line));
                }
                if let Some(column) = diagnostic.column {
                    region.insert("startColumn".to_string(), serde_json::Value::from(column));
                }
                let mut artifact = serde_json::Map::new();
                artifact.insert("uri".to_string(), serde_json::Value::String(file.clone()));
                let mut physical = serde_json::Map::new();
                physical.insert(
                    "artifactLocation".to_string(),
                    serde_json::Value::Object(artifact),
                );
                if !region.is_empty() {
                    physical.insert("region".to_string(), serde_json::Value::Object(region));
                }
                let mut location = serde_json::Map::new();
                location.insert(
                    "physicalLocation".to_string(),
                    serde_json::Value::Object(physical),
                );
                result.insert(
                    "locations".to_string(),
                    serde_json::Value::Array(vec![serde_json::Value::Object(location)]),
                );
            }
            let mut properties = serde_json::Map::new();
            if let Some(package) = &diagnostic.package {
                properties.insert(
                    "package".to_string(),
                    serde_json::Value::String(package.clone()),
                );
            }
            if let Some(module) = &diagnostic.module {
                properties.insert(
                    "module".to_string(),
                    serde_json::Value::String(module.clone()),
                );
            }
            if let Some(contract_ref) = &diagnostic.contract_ref {
                properties.insert(
                    "contractRef".to_string(),
                    serde_json::Value::String(contract_ref.clone()),
                );
            }
            if let Some(evidence) = &diagnostic.evidence {
                properties.insert(
                    "evidence".to_string(),
                    serde_json::Value::String(evidence.clone()),
                );
            }
            if let Some(hint) = &diagnostic.hint {
                properties.insert("hint".to_string(), serde_json::Value::String(hint.clone()));
            }
            if let Some(precision) = &diagnostic.precision {
                properties.insert(
                    "precision".to_string(),
                    sarif_string(&format!("{precision:?}").to_uppercase()),
                );
            }
            if !properties.is_empty() {
                result.insert(
                    "properties".to_string(),
                    serde_json::Value::Object(properties),
                );
            }
            serde_json::Value::Object(result)
        })
        .collect();
    let mut driver = serde_json::Map::new();
    driver.insert("name".to_string(), sarif_string("cargo-architecture"));
    driver.insert(
        "version".to_string(),
        sarif_string(env!("CARGO_PKG_VERSION")),
    );
    driver.insert(
        "informationUri".to_string(),
        sarif_string("https://github.com/mao2009/architecture-analyzer-rs"),
    );
    driver.insert(
        "rules".to_string(),
        serde_json::Value::Array(sarif_rule_descriptors()),
    );
    let mut tool = serde_json::Map::new();
    tool.insert("driver".to_string(), serde_json::Value::Object(driver));
    let mut run = serde_json::Map::new();
    run.insert("tool".to_string(), serde_json::Value::Object(tool));
    run.insert("results".to_string(), serde_json::Value::Array(results));
    let mut sarif = serde_json::Map::new();
    sarif.insert("version".to_string(), sarif_string("2.1.0"));
    sarif.insert(
        "$schema".to_string(),
        sarif_string("https://json.schemastore.org/sarif-2.1.0.json"),
    );
    sarif.insert(
        "runs".to_string(),
        serde_json::Value::Array(vec![serde_json::Value::Object(run)]),
    );
    serde_json::to_string_pretty(&serde_json::Value::Object(sarif))
        .unwrap_or_else(|_| "{\"version\":\"2.1.0\"}".to_string())
}

/// Legacy exit-code contract, unchanged: 0 clean, 1 violations, 2 strict gaps.
fn check_exit_code(diagnostics: &[Diagnostic], strict: bool) -> u8 {
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        // Strict-mode analysis gaps are analysis errors (exit 2); plain
        // violations are exit 1.
        let has_gap = diagnostics.iter().any(|diagnostic| {
            (diagnostic.rule_id == rules::RULE_UNRESOLVED
                || diagnostic.rule_id == rules::RULE_PROCESS_UNRESOLVED)
                && diagnostic.severity == Severity::Error
        });
        if has_gap && strict {
            2
        } else {
            1
        }
    } else {
        0
    }
}

/// Resolve HEAD evidence with git in the manifest/workspace directory.
///
/// `requested` defaults to `HEAD`. On any failure (no git metadata, unknown
/// revision, malformed output) both `requested` and `resolved` are `null` and
/// a reason is returned: a SHA is never fabricated.
fn is_full_lower_hex(value: &str) -> bool {
    value.len() == 40
        && value
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn head_dir(manifest: &Path) -> &Path {
    manifest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Run git in `dir`, returning trimmed stdout on success.
fn git_stdout(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|source| {
            format!(
                "head-unresolved: cannot run git in {}: {source}",
                dir.display()
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "head-unresolved: git {:?} failed in {}",
            args,
            dir.display()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The analyzer only reads Rust sources of workspace members plus manifests
/// and the contract. Untracked files outside those classes do not change the
/// analyzed content (e.g. a metrics log or `Cargo.lock`).
fn would_be_analyzed(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "rs")
        || path.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name == "Cargo.toml" || name == "architecture.contract.json"
        })
}

/// Validate an explicitly requested `--head` revision (AA-R02).
///
/// The reported SHA must be the commit the working tree actually is, and the
/// tree must not carry content the analyzer would read on top of it:
/// - the revision must resolve;
/// - it must equal the checked-out `HEAD`;
/// - tracked modifications and untracked analyzed files are rejected because
///   the analyzed content is then not the reported commit.
fn resolve_explicit_head(manifest: &Path, rev: &str) -> Result<HeadEvidence, String> {
    let dir = head_dir(manifest);
    let expression = format!("{rev}^{{commit}}");
    let resolved = git_stdout(dir, &["rev-parse", "--verify", &expression]).map_err(|_| {
        format!(
            "head-unresolved: could not resolve '{rev}' in {}",
            dir.display()
        )
    })?;
    if !is_full_lower_hex(&resolved) {
        return Err(format!(
            "head-unresolved: git returned a non-SHA for '{rev}' in {}",
            dir.display()
        ));
    }
    let worktree = git_stdout(dir, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| format!("head-unresolved: no git HEAD in {}", dir.display()))?;
    if resolved != worktree {
        return Err(format!(
            "head-mismatch: '{rev}' resolves to {resolved} but the working tree is at {worktree}"
        ));
    }
    let status = git_stdout(dir, &["status", "--porcelain", "--untracked-files=all"])?;
    check_tracked_status(&status, &worktree)?;
    for line in status.lines() {
        if line.starts_with("?? ") {
            let path = Path::new(line.get(3..).unwrap_or("").trim());
            if would_be_analyzed(path) {
                return Err(format!(
                    "head-dirty: untracked analyzed file '{}' is not part of commit {worktree}",
                    path.display()
                ));
            }
        }
    }
    Ok(HeadEvidence {
        requested: Some(rev.to_string()),
        resolved: Some(resolved),
        base: None,
    })
}

fn git_paths_succeed(dir: &Path, args: &[&str], paths: &[PathBuf]) -> bool {
    let mut command = std::process::Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        // Treat every path literally: a filename starting with ':' or
        // containing glob characters is not pathspec magic.
        .env("GIT_LITERAL_PATHSPECS", "1")
        .args(args);
    for path in paths {
        command.arg(path);
    }
    command
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Reject tracked files that are modified or deleted (staged or unstaged).
/// Untracked entries are handled separately: only ones the analyzer reads are
/// relevant, and ignore status is deliberately not consulted.
fn check_tracked_status(status: &str, worktree: &str) -> Result<(), String> {
    for line in status.lines() {
        if line.trim().is_empty() || line.starts_with("?? ") {
            continue;
        }
        return Err(format!(
            "head-dirty: tracked changes in the working tree; analyzed content is not commit {worktree}"
        ));
    }
    Ok(())
}

fn check_tracked_worktree(dir: &Path, worktree: &str) -> Result<(), String> {
    let status = git_stdout(dir, &["status", "--porcelain", "--untracked-files=all"])?;
    check_tracked_status(&status, worktree)
}

/// Verify that every source file the analyzer actually read is tracked at
/// HEAD and unmodified (AA-R02-F1).
///
/// Git ignore status is deliberately irrelevant: `walkdir` reads ignored
/// files too, so an ignored-but-analyzed file is not part of the commit. Paths
/// are passed as argv (never parsed from quoted porcelain output), so
/// Japanese names, spaces and other escapable characters compare exactly.
fn verify_analyzed_files(
    manifest: &Path,
    files: &std::collections::BTreeSet<PathBuf>,
) -> Result<(), String> {
    let dir = head_dir(manifest);
    let root =
        std::fs::canonicalize(dir).unwrap_or_else(|_| architecture_analyzer::normalize_path(dir));
    let mut relatives = Vec::new();
    for file in files {
        // cargo may canonicalize through symlinks (e.g. macOS /tmp); compare
        // canonical forms so a legitimate file is not reported as outside.
        let canonical = std::fs::canonicalize(file).unwrap_or_else(|_| file.clone());
        let relative = canonical.strip_prefix(&root).map_err(|_| {
            format!(
                "head-dirty: analyzed file '{}' is outside the workspace",
                file.display()
            )
        })?;
        if !relative.as_os_str().is_empty() {
            relatives.push(relative.to_path_buf());
        }
    }
    if relatives.is_empty() {
        return Ok(());
    }

    // Fast path: two argv checks over the whole set.
    if git_paths_succeed(dir, &["ls-files", "--error-unmatch", "--"], &relatives)
        && git_paths_succeed(dir, &["diff", "--quiet", "HEAD", "--"], &relatives)
    {
        return Ok(());
    }

    // Slow path: name the first offending file precisely.
    for relative in &relatives {
        let one = std::slice::from_ref(relative);
        if !git_paths_succeed(dir, &["ls-files", "--error-unmatch", "--"], one) {
            return Err(format!(
                "head-dirty: analyzed file '{}' is not tracked at HEAD",
                relative.display()
            ));
        }
        if !git_paths_succeed(dir, &["diff", "--quiet", "HEAD", "--"], one) {
            return Err(format!(
                "head-dirty: analyzed file '{}' is modified in the working tree",
                relative.display()
            ));
        }
    }
    Err("head-dirty: analyzed files do not match HEAD".to_string())
}

fn resolve_head(manifest: &Path, requested: Option<&str>) -> (HeadEvidence, Option<String>) {
    let rev = requested.unwrap_or("HEAD");
    let dir = head_dir(manifest);
    let expression = format!("{rev}^{{commit}}");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--verify", &expression])
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if is_full_lower_hex(&sha) {
                (
                    HeadEvidence {
                        requested: Some(rev.to_string()),
                        resolved: Some(sha),
                        base: None,
                    },
                    None,
                )
            } else {
                (
                    HeadEvidence::default(),
                    Some(format!(
                        "head-unresolved: git returned a non-SHA for '{rev}' in {}",
                        dir.display()
                    )),
                )
            }
        }
        _ => (
            HeadEvidence::default(),
            Some(format!(
                "head-unresolved: could not resolve '{rev}' in {} (no git metadata or unknown revision)",
                dir.display()
            )),
        ),
    }
}

fn append_metrics_record(path: &Path, record: &report::MetricsRecord) -> Result<(), String> {
    use std::io::Write;
    let line = serde_json::to_string(record)
        .map_err(|source| format!("cannot render metrics record: {source}"))?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| format!("cannot open metrics file {}: {source}", path.display()))?;
    writeln!(file, "{line}")
        .map_err(|source| format!("cannot append metrics file {}: {source}", path.display()))
}

fn cmd_check(
    cli: &Cli,
    format: Format,
    strict: bool,
    head: Option<String>,
    metrics_out: Option<PathBuf>,
    coverage_baseline: Option<PathBuf>,
) -> Result<ExitCode, String> {
    let started = Instant::now();
    let loaded = match load(cli) {
        Ok(loaded) => loaded,
        Err(message) => {
            let duration_ms = started.elapsed().as_millis() as u64;
            return emit_error_envelope(cli, format, head.as_deref(), &message, duration_ms);
        }
    };
    // An explicit --head is a claim about the analyzed tree, so validate it
    // before analyzing: it must resolve, equal the checked-out HEAD, and the
    // worktree must not carry content the analyzer would read on top of it.
    // The default (no --head) path keeps its historical behavior.
    let explicit_head = match head.as_deref() {
        Some(rev) => match resolve_explicit_head(&loaded.manifest, rev) {
            Ok(evidence) => Some(evidence),
            Err(message) => {
                let duration_ms = started.elapsed().as_millis() as u64;
                return emit_error_envelope(cli, format, Some(rev), &message, duration_ms);
            }
        },
        None => None,
    };
    let run = match analyze(&loaded, strict) {
        Ok(run) => run,
        Err(message) => {
            let duration_ms = started.elapsed().as_millis() as u64;
            return emit_error_envelope(cli, format, head.as_deref(), &message, duration_ms);
        }
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    // A stored coverage baseline only annotates the live counts; it never
    // suppresses a diagnostic. Any increase is reported and fails the
    // ratchet, so a baseline can never hide new unresolved records.
    let coverage_diff = match coverage_baseline {
        Some(path) => {
            if !matches!(format, Format::JsonReport) {
                return Err("--coverage-baseline requires --format json-report".to_string());
            }
            let text = std::fs::read_to_string(&path).map_err(|source| {
                format!("cannot read coverage baseline {}: {source}", path.display())
            })?;
            let baseline = report::CoverageBaseline::from_json_str(&text)?;
            Some(report::CoverageDiff::compare(&run.coverage, &baseline))
        }
        None => None,
    };
    let coverage_regressed = coverage_diff.as_ref().is_some_and(|diff| diff.regressed);
    let diagnostics = &run.diagnostics;
    let mut exit_code = check_exit_code(diagnostics, strict);
    if coverage_regressed && exit_code == 0 {
        // Ratchet failure: a legacy "clean" run becomes a violation, never a
        // silent pass. Existing violation/error exit codes are preserved.
        exit_code = 1;
    }
    let has_errors = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error);

    // HEAD is evidence, not a gate policy: it is only collected when the
    // caller asked for it (report/metrics) or supplied `--head`. An explicit
    // head was already validated above; the gate also rejects a
    // null/mismatched head when it requires one.
    let needs_evidence =
        matches!(format, Format::JsonReport) || metrics_out.is_some() || head.is_some();
    let (mut head_evidence, mut head_reason) = if let Some(evidence) = explicit_head {
        (evidence, None)
    } else if needs_evidence {
        resolve_head(&loaded.manifest, None)
    } else {
        (HeadEvidence::default(), None)
    };

    // AA-R02-F1: HEAD evidence may only be presented when the files the
    // analyzer actually read are tracked at HEAD and unmodified. An explicit
    // --head stays strict (exit 2); the default path keeps its exit code but
    // clears the evidence so a gate requiring HEAD is non-PASS.
    if head.is_some() {
        if let Err(message) = verify_analyzed_files(&loaded.manifest, &run.analyzed_files) {
            let duration_ms = started.elapsed().as_millis() as u64;
            return emit_error_envelope(cli, format, head.as_deref(), &message, duration_ms);
        }
    } else if head_evidence.resolved.is_some() {
        // AA-R02-F2: a tracked deletion or manifest change can remove files
        // from (or change) the analyzed set, so the analyzed-set check alone
        // cannot see it. Reuse the explicit path's tracked-change check; the
        // default path keeps its exit code and only drops HEAD evidence.
        let worktree = head_evidence.resolved.clone().unwrap_or_default();
        let verification = check_tracked_worktree(head_dir(&loaded.manifest), &worktree)
            .and_then(|()| verify_analyzed_files(&loaded.manifest, &run.analyzed_files));
        if let Err(message) = verification {
            head_evidence = HeadEvidence::default();
            head_reason = Some(message);
        }
    }

    let no_target = run.coverage.analyzed_targets == 0 && !has_errors;
    let state = if no_target {
        State::NotApplicable
    } else {
        State::Executed
    };
    let result = if no_target {
        CheckResult::NotEvaluated
    } else if has_errors || coverage_regressed {
        CheckResult::Fail
    } else {
        CheckResult::Pass
    };
    let mut reasons = Vec::new();
    if let Some(reason) = head_reason {
        reasons.push(reason);
    }
    if no_target {
        reasons.push("no workspace members to analyze".to_string());
    }
    if coverage_regressed {
        reasons.push("coverage regressed versus the stored baseline".to_string());
    }
    if result == CheckResult::Fail {
        reasons.push(format!(
            "{} error diagnostic(s)",
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .count()
        ));
    }
    let status = Status {
        state,
        result,
        reason: if reasons.is_empty() {
            None
        } else {
            Some(reasons.join("; "))
        },
    };

    // Where the loaded contract came from: an explicit `--contract` path, or
    // the repository's default contract (the candidate under review).
    let contract_source = contract_source(cli);
    let contract_path = loaded.contract_path.display().to_string();
    let report_input = ReportInput {
        tool_name: TOOL_NAME,
        tool_version: env!("CARGO_PKG_VERSION"),
        command: "check",
        diagnostics,
        coverage: run.coverage.clone(),
        head: head_evidence,
        contract_path: &contract_path,
        contract_digest: &loaded.contract_digest,
        contract_source,
        status,
        exit_code: i32::from(exit_code),
        duration_ms,
        files_analyzed: run.analyzed_files.len() as u64,
        coverage_diff,
    };

    match format {
        Format::JsonReport => {
            let report = report_input.build();
            let rendered = serde_json::to_string_pretty(&report)
                .map_err(|source| format!("cannot render json-report: {source}"))?;
            println!("{rendered}");
        }
        other => emit(other, diagnostics),
    }

    if let Some(path) = metrics_out {
        let timestamp_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0);
        append_metrics_record(&path, &report_input.metrics_record(timestamp_unix_ms))?;
    }

    Ok(ExitCode::from(exit_code))
}

/// Contract provenance for the envelope: an explicit `--contract` path, or
/// the repository's default contract (the candidate under review).
fn contract_source(cli: &Cli) -> &'static str {
    if cli.contract.is_some() {
        "explicit"
    } else {
        "candidate"
    }
}

/// Emit a best-effort ERROR envelope for `--format json-report`, then return
/// the error unchanged so stderr and exit code 2 are preserved.
///
/// Legacy formats are untouched (empty stdout). HEAD is resolved when git is
/// available; the contract digest covers whatever bytes exist at the resolved
/// path (empty hex when unreadable).
fn emit_error_envelope(
    cli: &Cli,
    format: Format,
    head: Option<&str>,
    message: &str,
    duration_ms: u64,
) -> Result<ExitCode, String> {
    if !matches!(format, Format::JsonReport) {
        return Err(message.to_string());
    }
    let manifest = resolve_manifest(cli);
    let contract_path = resolve_contract(cli, &manifest);
    let contract_path_display = contract_path.display().to_string();
    let (head_evidence, _) = resolve_head(&manifest, head);
    let contract_digest = std::fs::read(&contract_path)
        .map(|bytes| architecture_analyzer::sha256::sha256_hex(&bytes))
        .unwrap_or_default();
    let report_input = ReportInput {
        tool_name: TOOL_NAME,
        tool_version: env!("CARGO_PKG_VERSION"),
        command: "check",
        diagnostics: &[],
        coverage: report::Coverage::default(),
        head: head_evidence,
        contract_path: &contract_path_display,
        contract_digest: &contract_digest,
        contract_source: contract_source(cli),
        status: Status {
            state: State::Error,
            result: CheckResult::NotEvaluated,
            reason: Some(message.to_string()),
        },
        exit_code: 2,
        duration_ms,
        files_analyzed: 0,
        // No coverage baseline is read on the error path: nothing to diff.
        coverage_diff: None,
    };
    let rendered = serde_json::to_string_pretty(&report_input.build())
        .map_err(|source| format!("cannot render json-report: {source}"))?;
    println!("{rendered}");
    Err(message.to_string())
}

fn cmd_explain(cli: &Cli, format: Format) -> Result<ExitCode, String> {
    if matches!(format, Format::Sarif | Format::JsonReport) {
        return Err("--format sarif/json-report is only supported for `check`".to_string());
    }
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
        Format::Sarif => {
            unreachable!("sarif rejected above for `explain`");
        }
        Format::JsonReport => {
            unreachable!("json-report rejected above for `explain`");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_graph(cli: &Cli, format: Format) -> Result<ExitCode, String> {
    if matches!(format, Format::Sarif | Format::JsonReport) {
        return Err("--format sarif/json-report is only supported for `check`".to_string());
    }
    let loaded = load(cli)?;
    let graph = build_crate_graph(&loaded.manifest)
        .map_err(|source| format!("cargo metadata failed: {source}"))?;
    match format {
        Format::Human => {
            for edge in &graph.edges {
                // R3 lane B: surface the Cargo `features` recorded on each
                // edge so human and JSON graph outputs carry the same data.
                let features = if edge.features.is_empty() {
                    "-".to_string()
                } else {
                    edge.features.join(",")
                };
                println!(
                    "{} -> {} ({:?}{}, features=[{}])",
                    edge.from_crate,
                    edge.to_package,
                    edge.kind,
                    if edge.optional { ", optional" } else { "" },
                    features,
                );
            }
        }
        Format::Json => {
            // Explicit `Map` inserts (no `json!` macro) so the CLI's own
            // sources stay free of macro-expansion gaps the analyzer
            // reports as AA-RS-008 under `--strict`. Same keys/values as
            // the previous macro form.
            let edges: Vec<serde_json::Value> = graph
                .edges
                .iter()
                .map(|edge| {
                    let mut map = serde_json::Map::new();
                    map.insert(
                        "from".to_string(),
                        serde_json::Value::String(edge.from_crate.clone()),
                    );
                    map.insert(
                        "to".to_string(),
                        serde_json::Value::String(edge.to_package.clone()),
                    );
                    map.insert(
                        "extern_name".to_string(),
                        serde_json::Value::String(edge.to_extern_name.clone()),
                    );
                    map.insert(
                        "kind".to_string(),
                        serde_json::Value::String(format!("{:?}", edge.kind).to_lowercase()),
                    );
                    map.insert(
                        "optional".to_string(),
                        serde_json::Value::from(edge.optional),
                    );
                    map.insert(
                        "target_specific".to_string(),
                        serde_json::Value::from(edge.target_specific),
                    );
                    map.insert(
                        "features".to_string(),
                        serde_json::Value::Array(
                            edge.features
                                .iter()
                                .map(|feature| serde_json::Value::String(feature.clone()))
                                .collect(),
                        ),
                    );
                    serde_json::Value::Object(map)
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&edges).unwrap());
        }
        Format::Sarif => {
            unreachable!("sarif rejected above for `graph`");
        }
        Format::JsonReport => {
            unreachable!("json-report rejected above for `graph`");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Lane C (R3): trusted-vs-candidate contract diff (AA-RS-013).
///
/// Minimal hook: loads both files fail-closed and emits tamper diagnostics.
/// Exit 0 = no weakening, 1 = weakening found, 2 = unresolvable inputs.
fn cmd_diff(
    trusted: &Path,
    candidate: &Path,
    format: Format,
    strict: bool,
) -> Result<ExitCode, String> {
    if matches!(format, Format::JsonReport) {
        return Err("--format json-report is only supported for `check`".to_string());
    }
    let diagnostics =
        architecture_analyzer::contract_diff::diff_contract_files(trusted, candidate, strict)?;
    emit(format, &diagnostics);
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn cmd_trace_diff(
    left: &Path,
    right: &Path,
    domain: architecture_analyzer::trace::Domain,
    format: TraceFormat,
) -> Result<ExitCode, String> {
    let report = architecture_analyzer::trace::diff_files(left, right, domain)
        .map_err(|error| error.to_string())?;
    match format {
        TraceFormat::Human => print!("{}", report.render_human()),
        TraceFormat::Json => {
            let rendered = serde_json::to_string_pretty(&report)
                .map_err(|error| format!("cannot render trace diff: {error}"))?;
            println!("{rendered}");
        }
    }
    if report.is_equivalent() {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(1))
    }
}
