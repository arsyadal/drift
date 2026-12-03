use crate::diff::DiffStatus;
use crate::model::{
    ColumnDef, DatabaseEngine, DatabaseSchema, IndexDef, ObjectKind, SequenceDef, TableDef,
};
use crate::planner::DeploymentPlan;
use crate::DRIFT_VERSION;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct GeneratedScripts {
    pub forward_sql: String,
    pub rollback_sql: String,
    pub executable_statements: Vec<String>,
    pub irreversible_warnings: Vec<String>,
}

/// Generates reviewable forward synchronization SQL and best-effort rollback SQL
/// following the topological order of `DeploymentPlan`.
pub fn generate_scripts(
    plan: &DeploymentPlan,
    source: &DatabaseSchema,
    target: &DatabaseSchema,
) -> GeneratedScripts {
    let engine = source.engine;
    let sep = batch_separator(engine);

    let mut fwd = String::new();
    fwd.push_str(&format!(
        "-- =====================================================================\n\
         -- Drift v{DRIFT_VERSION} — Synchronization Script (REVIEW BEFORE APPLY)\n\
         -- Source : {}\n\
         -- Target : {}{}\n\
         -- Engine : {:?}\n\
         -- Planned: {} operations ({} blocked)\n\
         -- =====================================================================\n\n",
        plan.source,
        plan.target,
        if plan.target_protected { " [PROTECTED]" } else { "" },
        engine,
        plan.planned_count,
        plan.blocked_count
    ));

    let mut rbk = String::new();
    rbk.push_str(&format!(
        "-- =====================================================================\n\
         -- Drift v{DRIFT_VERSION} — Best-Effort Rollback Script (REVIEW BEFORE APPLY)\n\
         -- Reverts target '{}' back to pre-deployment state where safely possible.\n\
         -- Irreversible operations are marked explicitly and require a DB backup.\n\
         -- =====================================================================\n\n",
        plan.target
    ));

    let mut executable_statements = Vec::new();
    let mut irreversible_warnings = Vec::new();
    let mut rollback_blocks: Vec<String> = Vec::new();

    for op in &plan.operations {
        fwd.push_str(&format!(
            "-- [{:02}] {:?} | {} ({})\n-- Reason: {}\n",
            op.order,
            op.risk,
            op.action,
            op.kind.as_str(),
            op.reason
        ));

        if op.blocked {
            fwd.push_str(&format!(
                "-- [BLOCKED BY SAFETY POLICY] Manual DBA intervention required:\n-- {};\n\n",
                op.action
            ));
            irreversible_warnings.push(format!(
                "{} is blocked by safety policy and excluded from executable statements",
                op.action
            ));
            continue;
        }

        match (op.kind, op.status) {
            (ObjectKind::Sequence, DiffStatus::Added) => {
                if let Some(seq) = find_sequence(source, &op.object) {
                    let stmt = render_create_sequence(engine, seq);
                    push_stmt(&mut fwd, &mut executable_statements, &stmt, sep);
                    rollback_blocks.push(format!(
                        "-- Rollback added sequence {}\nDROP SEQUENCE {};\n{sep}\n",
                        op.object,
                        quote_qname(engine, &seq.schema, &seq.name)
                    ));
                }
            }
            (ObjectKind::Table, DiffStatus::Added) => {
                if let Some(tbl) = find_table(source, &op.object) {
                    let stmt = render_create_table(engine, tbl);
                    push_stmt(&mut fwd, &mut executable_statements, &stmt, sep);
                    rollback_blocks.push(format!(
                        "-- Rollback added table {} (verify no production data was written before dropping)\n-- DROP TABLE {};\n\n",
                        op.object,
                        quote_qname(engine, &tbl.schema, &tbl.name)
                    ));
                }
            }
            (ObjectKind::Table, DiffStatus::Modified) => {
                if let (Some(src_tbl), Some(tgt_tbl)) =
                    (find_table(source, &op.object), find_table(target, &op.object))
                {
                    let (stmts, rb_stmts, warns) = render_alter_table(engine, src_tbl, tgt_tbl);
                    for s in stmts {
                        push_stmt(&mut fwd, &mut executable_statements, &s, sep);
                    }
                    rollback_blocks.extend(rb_stmts);
                    irreversible_warnings.extend(warns);
                }
            }
            (ObjectKind::Index, DiffStatus::Added) => {
                if let Some(idx) = find_index(source, &op.object) {
                    let stmt = render_create_index(engine, idx);
                    push_stmt(&mut fwd, &mut executable_statements, &stmt, sep);
                    rollback_blocks.push(render_drop_index(engine, idx, sep));
                }
            }
            (ObjectKind::Index, DiffStatus::Modified) => {
                if let (Some(src_idx), Some(tgt_idx)) =
                    (find_index(source, &op.object), find_index(target, &op.object))
                {
                    let drop_stmt = render_drop_index_stmt(engine, tgt_idx);
                    let create_stmt = render_create_index(engine, src_idx);
                    push_stmt(&mut fwd, &mut executable_statements, &drop_stmt, sep);
                    push_stmt(&mut fwd, &mut executable_statements, &create_stmt, sep);
                    rollback_blocks.push(format!(
                        "-- Rollback index {}\n{};\n{sep}\n{};\n{sep}\n",
                        op.object,
                        render_drop_index_stmt(engine, src_idx),
                        render_create_index(engine, tgt_idx)
                    ));
                }
            }
            (ObjectKind::Procedure | ObjectKind::View | ObjectKind::Function, DiffStatus::Added) => {
                if let Some(sql) = find_programmable_sql(source, op.kind, &op.object) {
                    push_stmt(&mut fwd, &mut executable_statements, sql, sep);
                    let kind_kw = op.kind.as_str().to_uppercase();
                    rollback_blocks.push(format!(
                        "-- Rollback added {} {}\nDROP {} {};\n{sep}\n",
                        op.kind.as_str(),
                        op.object,
                        kind_kw,
                        op.object
                    ));
                }
            }
            (
                ObjectKind::Procedure | ObjectKind::View | ObjectKind::Function,
                DiffStatus::Modified,
            ) => {
                if let Some(sql) = find_programmable_sql(source, op.kind, &op.object) {
                    let alter_sql = to_create_or_alter(engine, sql);
                    push_stmt(&mut fwd, &mut executable_statements, &alter_sql, sep);
                }
                if let Some(prev_sql) = find_programmable_sql(target, op.kind, &op.object) {
                    let restore_sql = to_create_or_alter(engine, prev_sql);
                    rollback_blocks.push(format!(
                        "-- Restore previous {} {}\n{}\n{sep}\n",
                        op.kind.as_str(),
                        op.object,
                        restore_sql
                    ));
                }
            }
            (ObjectKind::Trigger, DiffStatus::Added) => {
                if let Some(trig) = find_trigger(source, &op.object) {
                    if let Some(sql) = &trig.definition {
                        push_stmt(&mut fwd, &mut executable_statements, sql, sep);
                    }
                    rollback_blocks.push(format!(
                        "-- Rollback added trigger {}\nDROP TRIGGER {};\n{sep}\n",
                        op.object, op.object
                    ));
                }
            }
            (ObjectKind::Trigger, DiffStatus::Modified) => {
                if let (Some(src_t), Some(tgt_t)) =
                    (find_trigger(source, &op.object), find_trigger(target, &op.object))
                {
                    if let Some(sql) = &src_t.definition {
                        let alter_sql = to_create_or_alter(engine, sql);
                        push_stmt(&mut fwd, &mut executable_statements, &alter_sql, sep);
                    }
                    if let Some(prev_sql) = &tgt_t.definition {
                        let restore_sql = to_create_or_alter(engine, prev_sql);
                        rollback_blocks.push(format!(
                            "-- Restore previous trigger {}\n{}\n{sep}\n",
                            op.object, restore_sql
                        ));
                    }
                }
            }
            (ObjectKind::AgentJob, _) => {
                fwd.push_str(&format!(
                    "-- [MANUAL REVIEW] SQL Server Agent job '{}' must be deployed via msdb sp_add_job / sp_update_job.\n\n",
                    op.object
                ));
                irreversible_warnings.push(format!(
                    "SQL Agent job {} requires manual msdb script review",
                    op.object
                ));
            }
            (_, DiffStatus::Removed) => {
                let kind_kw = op.kind.as_str().to_uppercase();
                let stmt = format!("DROP {} {}", kind_kw, op.object);
                push_stmt(&mut fwd, &mut executable_statements, &stmt, sep);
                let msg = format!(
                    "DROP {} {} has NO AUTOMATIC ROLLBACK — restore from backup required",
                    kind_kw, op.object
                );
                rollback_blocks.push(format!("-- [NO AUTOMATIC ROLLBACK] {msg}\n\n"));
                irreversible_warnings.push(msg);
            }
            _ => {
                fwd.push_str(&format!("-- Manual review required for {}\n\n", op.action));
            }
        }
    }

    // Rollback runs in reverse order of forward deployment
    for block in rollback_blocks.into_iter().rev() {
        rbk.push_str(&block);
    }

    GeneratedScripts {
        forward_sql: fwd,
        rollback_sql: rbk,
        executable_statements,
        irreversible_warnings,
    }
}

fn batch_separator(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Mssql => "GO",
        DatabaseEngine::Postgres | DatabaseEngine::Mysql => "",
    }
}

fn push_stmt(buf: &mut String, stmts: &mut Vec<String>, stmt: &str, sep: &str) {
    let trimmed = stmt.trim();
    if trimmed.is_empty() {
        return;
    }
    stmts.push(trimmed.to_string());
    buf.push_str(trimmed);
    if !trimmed.ends_with(';') && sep.is_empty() {
        buf.push(';');
    }
    buf.push('\n');
    if !sep.is_empty() {
        buf.push_str(sep);
        buf.push('\n');
    }
    buf.push('\n');
}

fn quote_ident(engine: DatabaseEngine, ident: &str) -> String {
    match engine {
        DatabaseEngine::Mssql => format!("[{ident}]"),
        DatabaseEngine::Postgres => format!("\"{ident}\""),
        DatabaseEngine::Mysql => format!("`{ident}`"),
    }
}

fn quote_qname(engine: DatabaseEngine, schema: &str, name: &str) -> String {
    if schema.is_empty() {
        quote_ident(engine, name)
    } else {
        format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, name))
    }
}

fn format_col_type(col: &ColumnDef) -> String {
    let dt = col.data_type.to_ascii_lowercase();
    match dt.as_str() {
        "varchar" | "char" | "varbinary" | "binary" => match col.max_length {
            Some(-1) => format!("{dt}(MAX)"),
            Some(n) if n > 0 => format!("{dt}({n})"),
            _ => dt,
        },
        "nvarchar" | "nchar" => match col.max_length {
            Some(-1) => format!("{dt}(MAX)"),
            Some(n) if n > 0 => format!("{dt}({})", n / 2),
            _ => dt,
        },
        "decimal" | "numeric" => match (col.precision, col.scale) {
            (Some(p), Some(s)) if p > 0 => format!("{dt}({p}, {s})"),
            _ => dt,
        },
        _ => col.data_type.clone(),
    }
}

fn render_create_table(engine: DatabaseEngine, table: &TableDef) -> String {
    let mut parts = Vec::new();
    for col in &table.columns {
        let mut def = format!(
            "    {} {}",
            quote_ident(engine, &col.name),
            format_col_type(col)
        );
        if col.is_identity && engine == DatabaseEngine::Mssql {
            def.push_str(" IDENTITY(1,1)");
        }
        def.push_str(if col.nullable { " NULL" } else { " NOT NULL" });
        if let Some(default_val) = &col.default_value {
            def.push_str(&format!(" DEFAULT {default_val}"));
        }
        parts.push(def);
    }
    if let Some(pk) = &table.primary_key {
        let cols: Vec<String> = pk.columns.iter().map(|c| quote_ident(engine, c)).collect();
        parts.push(format!(
            "    CONSTRAINT {} PRIMARY KEY ({})",
            quote_ident(engine, &pk.name),
            cols.join(", ")
        ));
    }
    format!(
        "CREATE TABLE {} (\n{}\n);",
        quote_qname(engine, &table.schema, &table.name),
        parts.join(",\n")
    )
}

fn render_alter_table(
    engine: DatabaseEngine,
    src: &TableDef,
    tgt: &TableDef,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut stmts = Vec::new();
    let mut rbk = Vec::new();
    let mut warns = Vec::new();
    let qname = quote_qname(engine, &src.schema, &src.name);

    let src_cols: BTreeMap<&str, &ColumnDef> =
        src.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let tgt_cols: BTreeMap<&str, &ColumnDef> =
        tgt.columns.iter().map(|c| (c.name.as_str(), c)).collect();

    for (name, sc) in &src_cols {
        match tgt_cols.get(name) {
            None => {
                let null_sql = if sc.nullable { "NULL" } else { "NOT NULL" };
                let default_sql = sc
                    .default_value
                    .as_ref()
                    .map(|d| format!(" DEFAULT {d}"))
                    .unwrap_or_default();
                stmts.push(format!(
                    "ALTER TABLE {qname} ADD {} {} {null_sql}{default_sql};",
                    quote_ident(engine, name),
                    format_col_type(sc)
                ));
                rbk.push(format!(
                    "-- Rollback added column {}.{name}\nALTER TABLE {qname} DROP COLUMN {};\n\n",
                    src.qualified_name(),
                    quote_ident(engine, name)
                ));
            }
            Some(tc) => {
                if sc.data_type != tc.data_type
                    || sc.max_length != tc.max_length
                    || sc.precision != tc.precision
                    || sc.scale != tc.scale
                    || sc.nullable != tc.nullable
                {
                    let null_sql = if sc.nullable { "NULL" } else { "NOT NULL" };
                    let stmt = match engine {
                        DatabaseEngine::Mssql => format!(
                            "ALTER TABLE {qname} ALTER COLUMN {} {} {null_sql};",
                            quote_ident(engine, name),
                            format_col_type(sc)
                        ),
                        DatabaseEngine::Postgres => format!(
                            "ALTER TABLE {qname} ALTER COLUMN {} TYPE {};",
                            quote_ident(engine, name),
                            format_col_type(sc)
                        ),
                        DatabaseEngine::Mysql => format!(
                            "ALTER TABLE {qname} MODIFY COLUMN {} {} {null_sql};",
                            quote_ident(engine, name),
                            format_col_type(sc)
                        ),
                    };
                    stmts.push(stmt);
                    let w = format!(
                        "Column type/nullability change on {}.{name} ({} -> {}) may be irreversible without backup",
                        src.qualified_name(),
                        format_col_type(tc),
                        format_col_type(sc)
                    );
                    rbk.push(format!("-- [REVIEW ROLLBACK] {w}\n\n"));
                    warns.push(w);
                }
            }
        }
    }

    for name in tgt_cols.keys() {
        if !src_cols.contains_key(name) {
            let w = format!(
                "Column removal on {}.{name} is destructive and commented out for safety",
                src.qualified_name()
            );
            stmts.push(format!(
                "-- [BLOCKED DESTRUCTIVE COLUMN DROP] ALTER TABLE {qname} DROP COLUMN {};",
                quote_ident(engine, name)
            ));
            warns.push(w);
        }
    }

    (stmts, rbk, warns)
}

fn render_create_index(engine: DatabaseEngine, idx: &IndexDef) -> String {
    let unique = if idx.is_unique { "UNIQUE " } else { "" };
    let clustered = match (engine, idx.is_clustered) {
        (DatabaseEngine::Mssql, true) => "CLUSTERED ",
        (DatabaseEngine::Mssql, false) => "NONCLUSTERED ",
        _ => "",
    };
    let cols: Vec<String> = idx
        .key_columns
        .iter()
        .map(|c| {
            format!(
                "{}{}",
                quote_ident(engine, &c.name),
                if c.descending { " DESC" } else { " ASC" }
            )
        })
        .collect();
    let mut sql = format!(
        "CREATE {unique}{clustered}INDEX {} ON {} ({})",
        quote_ident(engine, &idx.name),
        quote_qname(engine, &idx.schema, &idx.table_name),
        cols.join(", ")
    );
    if !idx.included_columns.is_empty() && engine != DatabaseEngine::Mysql {
        let inc: Vec<String> = idx
            .included_columns
            .iter()
            .map(|c| quote_ident(engine, c))
            .collect();
        sql.push_str(&format!(" INCLUDE ({})", inc.join(", ")));
    }
    if let Some(filter) = &idx.filter_definition {
        sql.push_str(&format!(" WHERE {filter}"));
    }
    sql.push(';');
    sql
}

fn render_drop_index_stmt(engine: DatabaseEngine, idx: &IndexDef) -> String {
    match engine {
        DatabaseEngine::Mssql => format!(
            "DROP INDEX {} ON {}",
            quote_ident(engine, &idx.name),
            quote_qname(engine, &idx.schema, &idx.table_name)
        ),
        DatabaseEngine::Postgres => {
            format!("DROP INDEX IF EXISTS {}", quote_qname(engine, &idx.schema, &idx.name))
        }
        DatabaseEngine::Mysql => format!(
            "DROP INDEX {} ON {}",
            quote_ident(engine, &idx.name),
            quote_qname(engine, &idx.schema, &idx.table_name)
        ),
    }
}

fn render_drop_index(engine: DatabaseEngine, idx: &IndexDef, sep: &str) -> String {
    format!(
        "-- Rollback added index {}.{}\n{};\n{sep}\n",
        idx.schema,
        idx.name,
        render_drop_index_stmt(engine, idx)
    )
}

fn render_create_sequence(engine: DatabaseEngine, seq: &SequenceDef) -> String {
    let cycle = if seq.is_cycling { "CYCLE" } else { "NO CYCLE" };
    format!(
        "CREATE SEQUENCE {} AS {} START WITH {} INCREMENT BY {} {};",
        quote_qname(engine, &seq.schema, &seq.name),
        seq.data_type,
        seq.start_value,
        seq.increment,
        cycle
    )
}

fn to_create_or_alter(engine: DatabaseEngine, sql: &str) -> String {
    let trimmed = sql.trim();
    let upper = trimmed.to_ascii_uppercase();
    if engine == DatabaseEngine::Mssql && upper.starts_with("CREATE ") && !upper.starts_with("CREATE OR ALTER ") {
        format!("CREATE OR ALTER {}", &trimmed[7..])
    } else if engine == DatabaseEngine::Postgres
        && upper.starts_with("CREATE ")
        && !upper.starts_with("CREATE OR REPLACE ")
    {
        format!("CREATE OR REPLACE {}", &trimmed[7..])
    } else {
        trimmed.to_string()
    }
}

fn find_table<'a>(schema: &'a DatabaseSchema, qname: &str) -> Option<&'a TableDef> {
    schema.tables.iter().find(|t| t.qualified_name() == qname)
}

fn find_index<'a>(schema: &'a DatabaseSchema, qname: &str) -> Option<&'a IndexDef> {
    schema
        .indexes
        .iter()
        .find(|i| format!("{}.{}", i.schema, i.name) == qname)
}

fn find_sequence<'a>(schema: &'a DatabaseSchema, qname: &str) -> Option<&'a SequenceDef> {
    schema
        .sequences
        .iter()
        .find(|s| format!("{}.{}", s.schema, s.name) == qname)
}

fn find_trigger<'a>(schema: &'a DatabaseSchema, qname: &str) -> Option<&'a crate::model::TriggerDef> {
    schema
        .triggers
        .iter()
        .find(|t| format!("{}.{}", t.schema, t.name) == qname)
}

fn find_programmable_sql<'a>(
    schema: &'a DatabaseSchema,
    kind: ObjectKind,
    qname: &str,
) -> Option<&'a str> {
    let list = match kind {
        ObjectKind::Procedure => &schema.procedures,
        ObjectKind::View => &schema.views,
        ObjectKind::Function => &schema.functions,
        _ => return None,
    };
    list.iter()
        .find(|o| format!("{}.{}", o.schema, o.name) == qname)
        .and_then(|o| o.definition.as_deref())
}
