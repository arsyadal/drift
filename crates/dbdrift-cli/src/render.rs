use colored::Colorize;
use dbdrift_core::diff::{DiffReport, DiffStatus};
use dbdrift_core::model::DatabaseSchema;
use dbdrift_core::planner::{DeploymentPlan, RiskLevel};
use similar::{ChangeTag, TextDiff};

pub fn render_diff_terminal(report: &DiffReport, show_sql: bool) {
    println!();
    println!("{} v{}", "Drift".bold(), report.drift_version);
    println!();

    println!("{:<10}{}", "Source".dimmed(), report.source.bold());
    if report.target_protected {
        println!(
            "{:<10}{} {}",
            "Target".dimmed(),
            report.target.bold(),
            "[PROTECTED]".red().bold()
        );
    } else {
        println!("{:<10}{}", "Target".dimmed(), report.target.bold());
    }
    println!(
        "{:<10}{}",
        "Mode".dimmed(),
        if report.read_only { "read-only" } else { "apply" }.cyan()
    );
    println!();

    for warning in &report.warnings {
        println!("{} {}", "WARN".yellow().bold(), warning);
    }
    if !report.warnings.is_empty() {
        println!();
    }

    println!(
        "{}",
        format!("+ {:02} added objects", report.summary.added).green()
    );
    println!(
        "{}",
        format!("- {:02} removed objects", report.summary.removed).red()
    );
    println!(
        "{}",
        format!("~ {:02} modified objects", report.summary.modified).yellow()
    );
    println!(
        "{}",
        format!("= {:02} identical objects", report.summary.identical).dimmed()
    );
    if report.summary.unknown > 0 {
        println!(
            "{}",
            format!("? {:02} unknown objects", report.summary.unknown)
                .magenta()
                .bold()
        );
    }
    println!();

    for obj in &report.objects {
        if obj.status == DiffStatus::Identical {
            continue;
        }
        let badge = match obj.status {
            DiffStatus::Added => "ADDED   ".green().bold(),
            DiffStatus::Removed => "REMOVED ".red().bold(),
            DiffStatus::Modified => "MODIFIED".yellow().bold(),
            DiffStatus::Unknown => "UNKNOWN ".magenta().bold(),
            DiffStatus::Identical => continue,
        };
        println!(
            "{}  {} {}",
            badge,
            obj.qualified_name().bold(),
            format!("({})", obj.kind.as_str()).dimmed()
        );

        for detail in &obj.details {
            println!("          {}", detail.dimmed());
        }
        if let Some(reason) = &obj.reason {
            println!("          {}", reason.magenta());
        }

        if show_sql {
            if let (Some(src_sql), Some(tgt_sql)) = (&obj.source_sql, &obj.target_sql) {
                let diff = TextDiff::from_lines(tgt_sql, src_sql);
                println!("          {}", "--- target (current)".red());
                println!("          {}", "+++ source (desired)".green());
                for change in diff.iter_all_changes() {
                    let (prefix, line) = match change.tag() {
                        ChangeTag::Delete => ("-", change.value().trim_end().red().to_string()),
                        ChangeTag::Insert => ("+", change.value().trim_end().green().to_string()),
                        ChangeTag::Equal => (" ", change.value().trim_end().dimmed().to_string()),
                    };
                    println!("          {prefix} {line}");
                }
            }
        }
    }

    println!();
    println!(
        "{} objects compared · {} differences",
        report.summary.total.to_string().bold(),
        report.summary.difference_count().to_string().bold()
    );
    println!("{}", "No changes applied.".dimmed());
}

pub fn render_inspect_terminal(env_name: &str, schema: &DatabaseSchema) {
    println!();
    println!("{} — Schema Inspection", "Drift".bold());
    println!("{:<12}{}", "Target".dimmed(), env_name.bold());
    println!("{:<12}{}", "Database".dimmed(), schema.database_name);
    println!("{:<12}{:?}", "Engine".dimmed(), schema.engine);
    println!();
    println!("  Tables:      {}", schema.tables.len());
    println!("  Indexes:     {}", schema.indexes.len());
    println!("  Procedures:  {}", schema.procedures.len());
    println!("  Views:       {}", schema.views.len());
    println!("  Functions:   {}", schema.functions.len());
    println!("  Triggers:    {}", schema.triggers.len());
    println!("  Sequences:   {}", schema.sequences.len());
    println!("  Total:       {}", schema.total_objects().to_string().bold());
    for warning in &schema.warnings {
        println!();
        println!("{} {}", "WARN".yellow().bold(), warning);
    }
}

pub fn render_plan_terminal(plan: &DeploymentPlan) {
    println!();
    println!("{}  {}", "Deployment plan".bold(), "[Preview only]".cyan());
    println!(
        "{} -> {}{}",
        plan.source.bold(),
        plan.target.bold(),
        if plan.target_protected {
            format!(" {}", "[PROTECTED]".red().bold())
        } else {
            String::new()
        }
    );
    println!();

    if plan.operations.is_empty() {
        println!("{}", "No operations planned. Target matches source.".green());
        return;
    }

    for op in &plan.operations {
        let risk = match op.risk {
            RiskLevel::Low => "LOW    ".green().bold(),
            RiskLevel::Review => "REVIEW ".yellow().bold(),
            RiskLevel::High => "HIGH   ".red().bold(),
            RiskLevel::Blocked => "BLOCKED".on_red().white().bold(),
        };
        println!("  {}  {}", risk, op.action.bold());
        println!("           {}", op.reason.dimmed());
    }

    println!();
    println!(
        "Planned operations: {} · Blocked operations: {}",
        plan.planned_count.to_string().bold(),
        plan.blocked_count.to_string().bold()
    );
    println!("{}", plan.disclaimer.dimmed());
}
