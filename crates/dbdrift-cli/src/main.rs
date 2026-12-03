mod render;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use dbdrift_core::adapter::DatabaseInspector;
use dbdrift_core::config::{DiffPolicy, DriftConfig, SafetyPolicy};
use dbdrift_core::diff::compare_schemas;
use dbdrift_core::model::{DatabaseSchema, ObjectKind};
use dbdrift_core::planner::build_plan;
use dbdrift_core::snapshot::SchemaSnapshot;
use dbdrift_mssql::MssqlInspector;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "drift",
    version,
    about = "Drift — Database Diff & Sync. Know what changed. Sync with confidence."
)]
struct Cli {
    /// Path to drift.toml configuration file
    #[arg(long, default_value = "drift.toml", global = true)]
    config: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum OutputFormat {
    Terminal,
    Json,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Initialize a drift.toml configuration file in the current directory
    Init {
        /// Project name written into drift.toml
        #[arg(long, default_value = "my-database-project")]
        name: String,

        /// Overwrite existing drift.toml
        #[arg(long)]
        force: bool,
    },

    /// Validate database connectivity and read-only metadata permissions
    Connect {
        /// Environment name defined in drift.toml
        env: String,
    },

    /// Inspect database metadata (read-only)
    Inspect {
        /// Environment name or local snapshot JSON path
        target: String,

        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,
    },

    /// Save a deterministic local schema snapshot (JSON + SHA-256)
    Snapshot {
        /// Environment name defined in drift.toml
        env: String,

        /// Output file path (defaults to <env>.snapshot.json)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Compare two database environments or local snapshot files (read-only)
    Diff {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Current target (environment name or snapshot JSON file)
        target: String,

        /// Filter object types (comma-separated: tables,indexes,procedures,views,functions,triggers,sequences)
        #[arg(long, value_delimiter = ',')]
        only: Option<Vec<String>>,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,

        /// Write report output to a file (especially useful with --format json)
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Show line-by-line SQL diff for modified programmable objects
        #[arg(long)]
        show_sql: bool,

        /// Override diff.ignore_whitespace
        #[arg(long)]
        ignore_whitespace: Option<bool>,

        /// Override diff.ignore_comments
        #[arg(long)]
        ignore_comments: Option<bool>,
    },

    /// Verify a target environment or snapshot against a baseline snapshot
    Verify {
        /// Target environment name or snapshot JSON file
        target: String,

        /// Baseline snapshot JSON file
        #[arg(long)]
        baseline: PathBuf,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,
    },

    /// Preview a read-only deployment plan with preliminary risk classification
    Plan {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Current target (environment name or snapshot JSON file)
        target: String,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{} {err:#}", "error:".red().bold());
            ExitCode::from(1)
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Commands::Init { name, force } => {
            if cli.config.exists() && !force {
                bail!(
                    "{} already exists. Pass --force to overwrite.",
                    cli.config.display()
                );
            }
            let template = DriftConfig::default_template(&name);
            std::fs::write(&cli.config, template).with_context(|| {
                format!("failed to write {}", cli.config.display())
            })?;
            println!(
                "{} Created {}",
                "OK".green().bold(),
                cli.config.display()
            );
            println!("Next steps:");
            println!("  1. Set environment variables (e.g., DRIFT_DEV_URL, DRIFT_PROD_URL)");
            println!("  2. Run `drift connect dev`");
            println!("  3. Run `drift diff dev prod`");
            Ok(ExitCode::SUCCESS)
        }

        Commands::Connect { env } => {
            let config = DriftConfig::load(&cli.config)?;
            let inspector = build_inspector(&config, &env)?;
            let status = inspector.test_connection().await?;
            println!("{} Connected to '{}'", "OK".green().bold(), env.bold());
            println!("  Database:        {}", status.database_name);
            println!("  Server:          {}", status.server_version);
            println!(
                "  VIEW DEFINITION: {}",
                if status.has_view_definition {
                    "granted".green().to_string()
                } else {
                    "missing".yellow().to_string()
                }
            );
            for w in status.warnings {
                println!("{} {}", "WARN".yellow().bold(), w);
            }
            Ok(ExitCode::SUCCESS)
        }

        Commands::Inspect { target, format } => {
            let config = DriftConfig::load(&cli.config).ok();
            let (label, schema, _) = load_source_or_env(&target, config.as_ref()).await?;
            match format {
                OutputFormat::Terminal => render::render_inspect_terminal(&label, &schema),
                OutputFormat::Json => {
                    println!("{}", serde_json::to_string_pretty(&schema)?);
                }
            }
            Ok(ExitCode::SUCCESS)
        }

        Commands::Snapshot { env, output } => {
            let config = DriftConfig::load(&cli.config)?;
            let inspector = build_inspector(&config, &env)?;
            let schema = inspector.inspect_schema().await?;
            let snapshot = SchemaSnapshot::new(&env, schema)?;
            let out_path = output.unwrap_or_else(|| PathBuf::from(format!("{env}.snapshot.json")));
            snapshot.save(&out_path)?;
            println!(
                "{} Saved snapshot for '{}' to {} ({} objects, sha256: {}...)",
                "OK".green().bold(),
                env.bold(),
                out_path.display(),
                snapshot.schema.total_objects(),
                &snapshot.sha256[..12]
            );
            Ok(ExitCode::SUCCESS)
        }

        Commands::Diff {
            source,
            target,
            only,
            format,
            output,
            show_sql,
            ignore_whitespace,
            ignore_comments,
        } => {
            let config = DriftConfig::load(&cli.config).ok();
            let mut policy = config
                .as_ref()
                .map(|c| c.diff.clone())
                .unwrap_or_else(DiffPolicy::default);
            if let Some(ws) = ignore_whitespace {
                policy.ignore_whitespace = ws;
            }
            if let Some(cm) = ignore_comments {
                policy.ignore_comments = cm;
            }

            let filter_kinds = parse_kind_filters(only)?;
            let (src_label, src_schema, _) = load_source_or_env(&source, config.as_ref()).await?;
            let (tgt_label, tgt_schema, tgt_protected) =
                load_source_or_env(&target, config.as_ref()).await?;

            let mappings = config
                .as_ref()
                .map(|c| c.mappings_for(&src_label, &tgt_label))
                .unwrap_or_else(BTreeMap::new);

            let report = compare_schemas(
                src_label,
                tgt_label,
                tgt_protected,
                &src_schema,
                &tgt_schema,
                &policy,
                &mappings,
                filter_kinds.as_deref(),
            );

            match format {
                OutputFormat::Terminal => {
                    render::render_diff_terminal(&report, show_sql);
                    if let Some(path) = output {
                        std::fs::write(&path, serde_json::to_string_pretty(&report)?)?;
                    }
                }
                OutputFormat::Json => {
                    let json = serde_json::to_string_pretty(&report)?;
                    if let Some(path) = output {
                        std::fs::write(&path, &json)?;
                    } else {
                        println!("{json}");
                    }
                }
            }

            if report.has_differences() {
                Ok(ExitCode::from(2))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }

        Commands::Verify {
            target,
            baseline,
            format,
        } => {
            let config = DriftConfig::load(&cli.config).ok();
            let policy = config
                .as_ref()
                .map(|c| c.diff.clone())
                .unwrap_or_else(DiffPolicy::default);
            let baseline_snap = SchemaSnapshot::load(&baseline)?;
            let (tgt_label, tgt_schema, tgt_protected) =
                load_source_or_env(&target, config.as_ref()).await?;

            let report = compare_schemas(
                format!("baseline:{}", baseline_snap.environment),
                tgt_label,
                tgt_protected,
                &baseline_snap.schema,
                &tgt_schema,
                &policy,
                &BTreeMap::new(),
                None,
            );

            match format {
                OutputFormat::Terminal => render::render_diff_terminal(&report, false),
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&report)?),
            }

            if report.has_differences() {
                Ok(ExitCode::from(2))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }

        Commands::Plan {
            source,
            target,
            format,
        } => {
            let config = DriftConfig::load(&cli.config).ok();
            let policy = config
                .as_ref()
                .map(|c| c.diff.clone())
                .unwrap_or_else(DiffPolicy::default);
            let safety = config
                .as_ref()
                .map(|c| c.safety.clone())
                .unwrap_or_else(SafetyPolicy::default);

            let (src_label, src_schema, _) = load_source_or_env(&source, config.as_ref()).await?;
            let (tgt_label, tgt_schema, tgt_protected) =
                load_source_or_env(&target, config.as_ref()).await?;
            let mappings = config
                .as_ref()
                .map(|c| c.mappings_for(&src_label, &tgt_label))
                .unwrap_or_else(BTreeMap::new);

            let report = compare_schemas(
                src_label,
                tgt_label,
                tgt_protected,
                &src_schema,
                &tgt_schema,
                &policy,
                &mappings,
                None,
            );
            let plan = build_plan(&report, &safety);

            match format {
                OutputFormat::Terminal => render::render_plan_terminal(&plan),
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&plan)?),
            }

            if plan.blocked_count > 0 {
                Ok(ExitCode::from(2))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
    }
}

fn parse_kind_filters(only: Option<Vec<String>>) -> Result<Option<Vec<ObjectKind>>> {
    match only {
        None => Ok(None),
        Some(items) => {
            let mut kinds = Vec::new();
            for item in items {
                let kind = ObjectKind::parse_filter(&item).ok_or_else(|| {
                    anyhow!(
                        "unsupported object filter '{item}'. Valid values: tables, indexes, procedures, views, functions, triggers, sequences"
                    )
                })?;
                kinds.push(kind);
            }
            Ok(Some(kinds))
        }
    }
}

async fn load_source_or_env(
    spec: &str,
    config: Option<&DriftConfig>,
) -> Result<(String, DatabaseSchema, bool)> {
    let path = Path::new(spec);
    if path.exists() || spec.ends_with(".json") {
        let snap = SchemaSnapshot::load(path)?;
        let protected = snap.environment.eq_ignore_ascii_case("prod")
            || snap.environment.eq_ignore_ascii_case("production");
        return Ok((snap.environment, snap.schema, protected));
    }

    let cfg = config.ok_or_else(|| {
        anyhow!("'{spec}' is not a snapshot file and no drift.toml configuration was found")
    })?;
    let env_cfg = cfg.environment(spec)?;
    let inspector = build_inspector(cfg, spec)?;
    let schema = inspector.inspect_schema().await?;
    Ok((spec.to_string(), schema, env_cfg.protected))
}

fn build_inspector(config: &DriftConfig, env_name: &str) -> Result<Box<dyn DatabaseInspector>> {
    let env_cfg = config.environment(env_name)?;
    let url = config.resolve_connection_url(env_name)?;
    match env_cfg.driver.to_ascii_lowercase().as_str() {
        "mssql" | "sqlserver" => Ok(Box::new(MssqlInspector::new(url, config.safety.clone()))),
        other => bail!("unsupported database driver '{other}' in MVP v0.1 (currently supported: mssql)"),
    }
}
