use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use dbdrift_core::adapter::{ConnectionStatus, DatabaseApplier, DatabaseInspector};
use dbdrift_core::config::SafetyPolicy;
use dbdrift_core::model::{
    ColumnDef, DatabaseEngine, DatabaseSchema, ForeignKeyDef, IndexColumn, IndexDef, PrimaryKeyDef,
    ProgrammableObject, SequenceDef, TableDef, TriggerDef,
};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Executor, PgPool, Row};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct PostgresInspector {
    connection_url: String,
    safety: SafetyPolicy,
}

impl PostgresInspector {
    pub fn new(connection_url: String, safety: SafetyPolicy) -> Self {
        Self {
            connection_url,
            safety,
        }
    }

    async fn pool(&self) -> Result<PgPool> {
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);
        PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(timeout)
            .connect(&self.connection_url)
            .await
            .context("failed to connect to PostgreSQL database")
    }
}

#[async_trait]
impl DatabaseInspector for PostgresInspector {
    async fn test_connection(&self) -> Result<ConnectionStatus> {
        let pool = self.pool().await?;
        let row = sqlx::query("SELECT version() AS ver, current_database() AS db")
            .fetch_one(&pool)
            .await?;
        let server_version: String = row.try_get("ver").unwrap_or_else(|_| "unknown".into());
        let database_name: String = row.try_get("db").unwrap_or_else(|_| "unknown".into());
        Ok(ConnectionStatus {
            connected: true,
            server_version,
            database_name,
            has_view_definition: true,
            warnings: vec![],
        })
    }

    async fn inspect_schema(&self) -> Result<DatabaseSchema> {
        let pool = self.pool().await?;
        let status = self.test_connection().await?;
        let mut schema = DatabaseSchema {
            engine: DatabaseEngine::Postgres,
            database_name: status.database_name,
            inspected_at: Utc::now(),
            tables: Vec::new(),
            indexes: Vec::new(),
            procedures: Vec::new(),
            views: Vec::new(),
            functions: Vec::new(),
            triggers: Vec::new(),
            sequences: Vec::new(),
            agent_jobs: Vec::new(),
            warnings: status.warnings,
        };

        // 1. Tables & Columns
        let mut table_map: BTreeMap<(String, String), TableDef> = BTreeMap::new();
        let col_rows = sqlx::query(
            r#"
            SELECT
                table_schema,
                table_name,
                column_name,
                ordinal_position::INT AS ordinal,
                udt_name AS data_type,
                character_maximum_length::INT AS max_length,
                numeric_precision::INT AS prec,
                numeric_scale::INT AS scale,
                (is_nullable = 'YES') AS nullable,
                column_default,
                (is_identity = 'YES') AS is_identity
            FROM information_schema.columns
            WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
            ORDER BY table_schema, table_name, ordinal_position
            "#,
        )
        .fetch_all(&pool)
        .await?;

        for row in col_rows {
            let sname: String = row.try_get("table_schema")?;
            let tname: String = row.try_get("table_name")?;
            let entry = table_map
                .entry((sname.clone(), tname.clone()))
                .or_insert_with(|| TableDef {
                    schema: sname,
                    name: tname,
                    columns: Vec::new(),
                    primary_key: None,
                    foreign_keys: Vec::new(),
                    constraints: Vec::new(),
                });
            entry.columns.push(ColumnDef {
                name: row.try_get("column_name")?,
                ordinal: row.try_get("ordinal")?,
                data_type: row.try_get("data_type")?,
                max_length: row.try_get("max_length").ok(),
                precision: row.try_get::<Option<i32>, _>("prec").ok().flatten().map(|v| v as u8),
                scale: row.try_get::<Option<i32>, _>("scale").ok().flatten().map(|v| v as u8),
                nullable: row.try_get("nullable")?,
                default_value: row.try_get("column_default").ok(),
                is_identity: row.try_get("is_identity").unwrap_or(false),
            });
        }

        // 2. Primary keys
        let pk_rows = sqlx::query(
            r#"
            SELECT
                tc.table_schema,
                tc.table_name,
                tc.constraint_name,
                kcu.column_name
            FROM information_schema.table_constraints tc
            JOIN information_schema.key_column_usage kcu
              ON tc.constraint_name = kcu.constraint_name
             AND tc.table_schema = kcu.table_schema
            WHERE tc.constraint_type = 'PRIMARY KEY'
              AND tc.table_schema NOT IN ('pg_catalog', 'information_schema')
            ORDER BY tc.table_schema, tc.table_name, kcu.ordinal_position
            "#,
        )
        .fetch_all(&pool)
        .await?;

        for row in pk_rows {
            let sname: String = row.try_get("table_schema")?;
            let tname: String = row.try_get("table_name")?;
            let cname: String = row.try_get("constraint_name")?;
            let col: String = row.try_get("column_name")?;
            if let Some(tbl) = table_map.get_mut(&(sname, tname)) {
                let pk = tbl.primary_key.get_or_insert_with(|| PrimaryKeyDef {
                    name: cname,
                    columns: Vec::new(),
                });
                pk.columns.push(col);
            }
        }

        // 3. Foreign keys
        let fk_rows = sqlx::query(
            r#"
            SELECT
                tc.table_schema,
                tc.table_name,
                tc.constraint_name,
                kcu.column_name,
                ccu.table_schema AS ref_schema,
                ccu.table_name AS ref_table,
                ccu.column_name AS ref_column,
                rc.delete_rule,
                rc.update_rule
            FROM information_schema.table_constraints tc
            JOIN information_schema.key_column_usage kcu
              ON tc.constraint_name = kcu.constraint_name
             AND tc.table_schema = kcu.table_schema
            JOIN information_schema.referential_constraints rc
              ON tc.constraint_name = rc.constraint_name
             AND tc.table_schema = rc.constraint_schema
            JOIN information_schema.constraint_column_usage ccu
              ON rc.unique_constraint_name = ccu.constraint_name
             AND rc.unique_constraint_schema = ccu.constraint_schema
            WHERE tc.constraint_type = 'FOREIGN KEY'
              AND tc.table_schema NOT IN ('pg_catalog', 'information_schema')
            ORDER BY tc.table_schema, tc.table_name, tc.constraint_name, kcu.ordinal_position
            "#,
        )
        .fetch_all(&pool)
        .await?;

        let mut fk_map: BTreeMap<(String, String, String), ForeignKeyDef> = BTreeMap::new();
        for row in fk_rows {
            let sname: String = row.try_get("table_schema")?;
            let tname: String = row.try_get("table_name")?;
            let fkname: String = row.try_get("constraint_name")?;
            let entry = fk_map
                .entry((sname, tname, fkname.clone()))
                .or_insert_with(|| ForeignKeyDef {
                    name: fkname,
                    columns: Vec::new(),
                    referenced_schema: row.try_get("ref_schema").unwrap_or_else(|_| "public".into()),
                    referenced_table: row.try_get("ref_table").unwrap_or_default(),
                    referenced_columns: Vec::new(),
                    on_delete: row.try_get("delete_rule").unwrap_or_else(|_| "NO ACTION".into()),
                    on_update: row.try_get("update_rule").unwrap_or_else(|_| "NO ACTION".into()),
                });
            entry.columns.push(row.try_get("column_name")?);
            entry.referenced_columns.push(row.try_get("ref_column")?);
        }
        for ((s, t, _), fk) in fk_map {
            if let Some(tbl) = table_map.get_mut(&(s, t)) {
                tbl.foreign_keys.push(fk);
            }
        }
        schema.tables = table_map.into_values().collect();

        // 4. Non-PK Indexes
        let idx_rows = sqlx::query(
            r#"
            SELECT
                n.nspname AS schema_name,
                t.relname AS table_name,
                i.relname AS index_name,
                ix.indisunique AS is_unique,
                ix.indisclustered AS is_clustered,
                pg_get_expr(ix.indpred, ix.indrelid) AS filter_def,
                a.attname AS col_name
            FROM pg_index ix
            JOIN pg_class i ON i.oid = ix.indexrelid
            JOIN pg_class t ON t.oid = ix.indrelid
            JOIN pg_namespace n ON n.oid = t.relnamespace
            JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey)
            WHERE NOT ix.indisprimary
              AND n.nspname NOT IN ('pg_catalog', 'information_schema')
            ORDER BY n.nspname, t.relname, i.relname, a.attnum
            "#,
        )
        .fetch_all(&pool)
        .await?;

        let mut idx_map: BTreeMap<(String, String, String), IndexDef> = BTreeMap::new();
        for row in idx_rows {
            let sname: String = row.try_get("schema_name")?;
            let tname: String = row.try_get("table_name")?;
            let iname: String = row.try_get("index_name")?;
            let entry = idx_map
                .entry((sname.clone(), tname.clone(), iname.clone()))
                .or_insert_with(|| IndexDef {
                    schema: sname,
                    table_name: tname,
                    name: iname,
                    is_unique: row.try_get("is_unique").unwrap_or(false),
                    is_clustered: row.try_get("is_clustered").unwrap_or(false),
                    key_columns: Vec::new(),
                    included_columns: Vec::new(),
                    filter_definition: row.try_get("filter_def").ok(),
                });
            entry.key_columns.push(IndexColumn {
                name: row.try_get("col_name")?,
                descending: false,
            });
        }
        schema.indexes = idx_map.into_values().collect();

        // 5. Views
        let view_rows = sqlx::query(
            r#"
            SELECT table_schema, table_name, view_definition
            FROM information_schema.views
            WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
            ORDER BY table_schema, table_name
            "#,
        )
        .fetch_all(&pool)
        .await?;
        for row in view_rows {
            let def: Option<String> = row.try_get("view_definition").ok();
            schema.views.push(ProgrammableObject {
                schema: row.try_get("table_schema")?,
                name: row.try_get("table_name")?,
                definition_accessible: def.is_some(),
                definition: def,
                parameters: vec![],
                options: BTreeMap::new(),
            });
        }

        // 6. Functions & Procedures
        let func_rows = sqlx::query(
            r#"
            SELECT
                n.nspname AS schema_name,
                p.proname AS obj_name,
                p.prokind::TEXT AS kind,
                pg_get_functiondef(p.oid) AS def
            FROM pg_proc p
            JOIN pg_namespace n ON n.oid = p.pronamespace
            WHERE n.nspname NOT IN ('pg_catalog', 'information_schema')
              AND p.prokind IN ('f', 'p')
            ORDER BY n.nspname, p.proname
            "#,
        )
        .fetch_all(&pool)
        .await?;
        for row in func_rows {
            let kind: String = row.try_get("kind")?;
            let def: Option<String> = row.try_get("def").ok();
            let obj = ProgrammableObject {
                schema: row.try_get("schema_name")?,
                name: row.try_get("obj_name")?,
                definition_accessible: def.is_some(),
                definition: def,
                parameters: vec![],
                options: BTreeMap::new(),
            };
            if kind == "p" {
                schema.procedures.push(obj);
            } else {
                schema.functions.push(obj);
            }
        }

        // 7. Triggers
        let trig_rows = sqlx::query(
            r#"
            SELECT
                n.nspname AS schema_name,
                c.relname AS table_name,
                t.tgname AS trigger_name,
                (t.tgenabled = 'D') AS is_disabled,
                pg_get_triggerdef(t.oid) AS def
            FROM pg_trigger t
            JOIN pg_class c ON c.oid = t.tgrelid
            JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE NOT t.tgisinternal
              AND n.nspname NOT IN ('pg_catalog', 'information_schema')
            ORDER BY n.nspname, c.relname, t.tgname
            "#,
        )
        .fetch_all(&pool)
        .await?;
        for row in trig_rows {
            let def: Option<String> = row.try_get("def").ok();
            schema.triggers.push(TriggerDef {
                schema: row.try_get("schema_name")?,
                table_name: row.try_get("table_name")?,
                name: row.try_get("trigger_name")?,
                is_disabled: row.try_get("is_disabled").unwrap_or(false),
                is_instead_of: false,
                definition_accessible: def.is_some(),
                definition: def,
            });
        }

        // 8. Sequences
        let seq_rows = sqlx::query(
            r#"
            SELECT
                sequence_schema,
                sequence_name,
                data_type,
                start_value::TEXT AS start_value,
                increment::TEXT AS increment_val,
                (cycle_option = 'YES') AS is_cycling
            FROM information_schema.sequences
            WHERE sequence_schema NOT IN ('pg_catalog', 'information_schema')
            ORDER BY sequence_schema, sequence_name
            "#,
        )
        .fetch_all(&pool)
        .await?;
        for row in seq_rows {
            schema.sequences.push(SequenceDef {
                schema: row.try_get("sequence_schema")?,
                name: row.try_get("sequence_name")?,
                data_type: row.try_get("data_type")?,
                start_value: row.try_get("start_value")?,
                increment: row.try_get("increment_val")?,
                is_cycling: row.try_get("is_cycling").unwrap_or(false),
            });
        }

        schema.sort_deterministic();
        Ok(schema)
    }
}

#[async_trait]
impl DatabaseApplier for PostgresInspector {
    async fn execute_batch(&self, statements: &[String]) -> Result<usize> {
        let pool = self.pool().await?;
        let mut tx = pool.begin().await?;
        let mut executed = 0usize;
        for stmt in statements {
            let trimmed = stmt.trim();
            if trimmed.is_empty() || trimmed.starts_with("--") {
                continue;
            }
            tx.execute(trimmed).await?;
            executed += 1;
        }
        tx.commit().await?;
        Ok(executed)
    }
}
