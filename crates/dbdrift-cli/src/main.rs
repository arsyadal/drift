mod render;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use dbdrift_core::adapter::{DatabaseApplier, DatabaseInspector};
use dbdrift_core::apply::validate_apply_guard;
use dbdrift_core::config::{DiffPolicy, DriftConfig, SafetyPolicy};
use dbdrift_core::diff::compare_schemas;
use dbdrift_core::model::{DatabaseSchema, ObjectKind};
use dbdrift_core::planner::build_plan_with_dependencies;
use dbdrift_core::snapshot::SchemaSnapshot;
use dbdrift_core::sqlgen::generate_scripts;
use dbdrift_data::{
    compare_table_data, DataDiffSpec, DataFixture, DataReader, InMemoryDataReader,
};
use dbdrift_mssql::MssqlInspector;
use dbdrift_mysql::MysqlInspector;
use dbdrift_postgres::PostgresInspector;
use dbdrift_report::{
    render_data_diff_html, render_data_diff_markdown, render_diff_html, render_diff_markdown,
};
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
    Html,
    Markdown,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum ExportFormat {
    Html,
    Markdown,
    Json,
}

#[derive(Subcommand, Debug)]
enum DataCommands {
    /// Compare opt-in table rows using memory-bounded streaming and SHA-256 hashing
    Diff {
        /// Source environment or offline data fixture JSON
        source: String,

        /// Target environment or offline data fixture JSON
        target: String,

        /// Qualified table name (e.g., dbo.TB_M_PART)
        #[arg(long)]
        table: String,

        /// Primary or unique comparison key columns (comma-separated)
        #[arg(long, value_delimiter = ',')]
        key: Vec<String>,

        /// Columns to exclude from row hash comparison (comma-separated)
        #[arg(long, value_delimiter = ',')]
        exclude: Vec<String>,

        /// Optional SQL WHERE predicate for filtered comparison
        #[arg(long = "where")]
        where_clause: Option<String>,

        /// Streaming chunk size
        #[arg(long)]
        batch_size: Option<usize>,

        /// Opt-in to include actual column values in the report (redacted by default)
        #[arg(long)]
        include_values: bool,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,

        /// Optional file path to write report
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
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

        /// Filter object types (comma-separated: tables,indexes,procedures,views,functions,triggers,sequences,jobs)
        #[arg(long, value_delimiter = ',')]
        only: Option<Vec<String>>,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,

        /// Write report output to a file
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

    /// Preview a dependency-ordered deployment plan and generate reviewable SQL / rollback scripts
    Plan {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Current target (environment name or snapshot JSON file)
        target: String,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Terminal)]
        format: OutputFormat,

        /// Write reviewable forward synchronization SQL script to path
        #[arg(long)]
        sql: Option<PathBuf>,

        /// Write best-effort rollback SQL script to path
        #[arg(long)]
        rollback: Option<PathBuf>,
    },

    /// Export comparison report as standalone HTML, Markdown, or JSON
    Export {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Current target (environment name or snapshot JSON file)
        target: String,

        /// Report format
        #[arg(long, value_enum, default_value_t = ExportFormat::Html)]
        format: ExportFormat,

        /// Output file path (prints to stdout if omitted)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Row-level opt-in data comparison commands
    Data {
        #[command(subcommand)]
        command: DataCommands,
    },

    /// Launch interactive Ratatui terminal UI with side-by-side SQL diff
    Tui {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Current target (environment name or snapshot JSON file)
        target: String,
    },

    /// Controlled non-production apply (strictly guarded by safety policy)
    Apply {
        /// Desired source (environment name or snapshot JSON file)
        source: String,

        /// Non-production target environment defined in drift.toml
        target: String,

        /// Explicit target environment name confirmation (must match `target`)
        #[arg(long)]
        confirm: Option<String>,

        /// Preview without executing SQL statements
        #[arg(long)]
        dry_run: bool,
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
            std::fs::write(&cli.config, template)
                .with_context(|| format!("failed to write {}", cli.config.display()))?;
            println!("{} Created {}", "OK".green().bold(), cli.config.display());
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
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&schema)?),
                _ => bail!("inspect supports --format terminal or json"),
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

            emit_diff_report(&report, format, output.as_deref(), show_sql)?;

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

            emit_diff_report(&report, format, None, false)?;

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
            sql,
            rollback,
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
            let plan = build_plan_with_dependencies(&report, Some(&src_schema), &safety);

            match format {
                OutputFormat::Terminal => render::render_plan_terminal(&plan),
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&plan)?),
                _ => bail!("plan supports --format terminal or json"),
            }

            if sql.is_some() || rollback.is_some() {
                let scripts = generate_scripts(&plan, &src_schema, &tgt_schema);
                if let Some(sql_path) = sql {
                    std::fs::write(&sql_path, &scripts.forward_sql)?;
                    println!(
                        "{} Wrote synchronization SQL script to {}",
                        "OK".green().bold(),
                        sql_path.display()
                    );
                }
                if let Some(rb_path) = rollback {
                    std::fs::write(&rb_path, &scripts.rollback_sql)?;
                    println!(
                        "{} Wrote best-effort rollback script to {}",
                        "OK".green().bold(),
                        rb_path.display()
                    );
                }
            }

            if plan.blocked_count > 0 {
                Ok(ExitCode::from(2))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }

        Commands::Export {
            source,
            target,
            format,
            output,
        } => {
            let config = DriftConfig::load(&cli.config).ok();
            let policy = config
                .as_ref()
                .map(|c| c.diff.clone())
                .unwrap_or_else(DiffPolicy::default);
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

            let out_fmt = match format {
                ExportFormat::Html => OutputFormat::Html,
                ExportFormat::Markdown => OutputFormat::Markdown,
                ExportFormat::Json => OutputFormat::Json,
            };
            emit_diff_report(&report, out_fmt, output.as_deref(), false)?;
            Ok(ExitCode::SUCCESS)
        }

        Commands::Data { command } => match command {
            DataCommands::Diff {
                source,
                target,
                table,
                key,
                exclude,
                where_clause,
                batch_size,
                include_values,
                format,
                output,
            } => {
                let config = DriftConfig::load(&cli.config).ok();
                let default_batch = config.as_ref().map(|c| c.data.batch_size).unwrap_or(10_000);
                let default_include = config
                    .as_ref()
                    .map(|c| c.data.include_values_in_report)
                    .unwrap_or(false);

                let spec = DataDiffSpec {
                    table: table.clone(),
                    key_columns: key.clone(),
                    exclude_columns: exclude,
                    where_clause,
                    batch_size: batch_size.unwrap_or(default_batch),
                    include_values_in_report: include_values || default_include,
                    max_diff_samples: 500,
                };

                let (src_label, src_reader) =
                    build_data_reader(&source, &table, &key, config.as_ref())?;
                let (tgt_label, tgt_reader) =
                    build_data_reader(&target, &table, &key, config.as_ref())?;

                let report = compare_table_data(
                    src_label,
                    tgt_label,
                    src_reader.as_ref(),
                    tgt_reader.as_ref(),
                    &spec,
                )
                .await?;

                match format {
                    OutputFormat::Terminal => {
                        render::render_data_diff_terminal(&report);
                        if let Some(path) = output {
                            std::fs::write(&path, serde_json::to_string_pretty(&report)?)?;
                        }
                    }
                    OutputFormat::Json => {
                        write_or_print(serde_json::to_string_pretty(&report)?, output.as_deref())?;
                    }
                    OutputFormat::Html => {
                        write_or_print(render_data_diff_html(&report), output.as_deref())?;
                    }
                    OutputFormat::Markdown => {
                        write_or_print(render_data_diff_markdown(&report), output.as_deref())?;
                    }
                }

                if report.summary.total_differences() > 0 {
                    Ok(ExitCode::from(2))
                } else {
                    Ok(ExitCode::SUCCESS)
                }
            }
        },

        Commands::Tui { source, target } => {
            let config = DriftConfig::load(&cli.config).ok();
            let policy = config
                .as_ref()
                .map(|c| c.diff.clone())
                .unwrap_or_else(DiffPolicy::default);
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
            dbdrift_tui::run_tui(report)?;
            Ok(ExitCode::SUCCESS)
        }

        Commands::Apply {
            source,
            target,
            confirm,
            dry_run,
        } => {
            let config = DriftConfig::load(&cli.config)?;
            let (src_label, src_schema, _) = load_source_or_env(&source, Some(&config)).await?;
            let (tgt_label, tgt_schema, tgt_protected) =
                load_source_or_env(&target, Some(&config)).await?;
            let mappings = config.mappings_for(&src_label, &tgt_label);

            let report = compare_schemas(
                src_label,
                tgt_label,
                tgt_protected,
                &src_schema,
                &tgt_schema,
                &config.diff,
                &mappings,
                None,
            );
            let plan = build_plan_with_dependencies(&report, Some(&src_schema), &config.safety);
            let scripts = generate_scripts(&plan, &src_schema, &tgt_schema);

            render::render_plan_terminal(&plan);

            validate_apply_guard(
                &plan,
                &scripts.executable_statements,
                &config.safety,
                confirm.as_deref(),
            )?;

            if dry_run {
                println!(
                    "{} Dry-run validated {} executable statement(s). No changes applied.",
                    "OK".green().bold(),
                    scripts.executable_statements.len()
                );
                return Ok(ExitCode::SUCCESS);
            }

            let applier = build_applier(&config, &target)?;
            let count = applier.execute_batch(&scripts.executable_statements).await?;
            println!(
                "{} Applied {} statement(s) to '{}'.",
                "OK".green().bold(),
                count,
                target.bold()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn emit_diff_report(
    report: &dbdrift_core::diff::DiffReport,
    format: OutputFormat,
    output: Option<&Path>,
    show_sql: bool,
) -> Result<()> {
    match format {
        OutputFormat::Terminal => {
            render::render_diff_terminal(report, show_sql);
            if let Some(path) = output {
                std::fs::write(path, serde_json::to_string_pretty(report)?)?;
            }
        }
        OutputFormat::Json => {
            write_or_print(serde_json::to_string_pretty(report)?, output)?;
        }
        OutputFormat::Html => {
            write_or_print(render_diff_html(report), output)?;
        }
        OutputFormat::Markdown => {
            write_or_print(render_diff_markdown(report), output)?;
        }
    }
    Ok(())
}

fn write_or_print(content: String, output: Option<&Path>) -> Result<()> {
    if let Some(path) = output {
        std::fs::write(path, &content)?;
        println!("{} Wrote report to {}", "OK".green().bold(), path.display());
    } else {
        println!("{content}");
    }
    Ok(())
}

fn parse_kind_filters(only: Option<Vec<String>>) -> Result<Option<Vec<ObjectKind>>> {
    match only {
        None => Ok(None),
        Some(items) => {
            let mut kinds = Vec::new();
            for item in items {
                let kind = ObjectKind::parse_filter(&item).ok_or_else(|| {
                    anyhow!(
                        "unsupported object filter '{item}'. Valid values: tables, indexes, procedures, views, functions, triggers, sequences, jobs"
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
        "postgres" | "postgresql" => Ok(Box::new(PostgresInspector::new(
            url,
            config.safety.clone(),
        ))),
        "mysql" | "mariadb" => Ok(Box::new(MysqlInspector::new(url, config.safety.clone()))),
        other => bail!(
            "unsupported database driver '{other}' (supported: mssql, postgres, mysql)"
        ),
    }
}

fn build_applier(config: &DriftConfig, env_name: &str) -> Result<Box<dyn DatabaseApplier>> {
    let env_cfg = config.environment(env_name)?;
    let url = config.resolve_connection_url(env_name)?;
    match env_cfg.driver.to_ascii_lowercase().as_str() {
        "mssql" | "sqlserver" => Ok(Box::new(MssqlInspector::new(url, config.safety.clone()))),
        "postgres" | "postgresql" => Ok(Box::new(PostgresInspector::new(
            url,
            config.safety.clone(),
        ))),
        "mysql" | "mariadb" => Ok(Box::new(MysqlInspector::new(url, config.safety.clone()))),
        other => bail!(
            "unsupported database driver '{other}' (supported: mssql, postgres, mysql)"
        ),
    }
}

fn build_data_reader(
    spec: &str,
    table: &str,
    key_columns: &[String],
    config: Option<&DriftConfig>,
) -> Result<(String, Box<dyn DataReader>)> {
    let path = Path::new(spec);
    if path.exists() || spec.ends_with(".json") {
        let fixture = DataFixture::load(path)?;
        let env = fixture.environment.clone();
        let reader = InMemoryDataReader::from_fixture(&fixture, table, key_columns)?;
        return Ok((env, Box::new(reader)));
    }

    let cfg = config.ok_or_else(|| {
        anyhow!("'{spec}' is not a data fixture file and no drift.toml configuration was found")
    })?;
    let env_cfg = cfg.environment(spec)?;
    let url = cfg.resolve_connection_url(spec)?;
    match env_cfg.driver.to_ascii_lowercase().as_str() {
        "mssql" | "sqlserver" => Ok((
            spec.to_string(),
            Box::new(MssqlInspector::new(url, cfg.safety.clone())),
        )),
        other => bail!("live data diff currently supports mssql or offline JSON fixtures (got '{other}')"),
    }
}
