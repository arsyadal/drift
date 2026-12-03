use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use dbdrift_core::adapter::{ConnectionStatus, DatabaseApplier, DatabaseInspector};
use dbdrift_core::config::SafetyPolicy;
use dbdrift_core::model::{
    ColumnDef, DatabaseEngine, DatabaseSchema, ForeignKeyDef, IndexColumn, IndexDef, PrimaryKeyDef,
    ProgrammableObject, TableDef, TriggerDef,
};
use sqlx::mysql::MySqlPoolOptions;
use sqlx::{Executor, MySqlPool, Row};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct MysqlInspector {
    connection_url: String,
    safety: SafetyPolicy,
}

impl MysqlInspector {
    pub fn new(connection_url: String, safety: SafetyPolicy) -> Self {
        Self {
            connection_url,
            safety,
        }
    }

    async fn pool(&self) -> Result<MySqlPool> {
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);
        MySqlPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(timeout)
            .connect(&self.connection_url)
            .await
            .context("failed to connect to MySQL/MariaDB database")
    }
}

#[async_trait]
impl DatabaseInspector for MysqlInspector {
    async fn test_connection(&self) -> Result<ConnectionStatus> {
        let pool = self.pool().await?;
        let row = sqlx::query("SELECT VERSION() AS ver, DATABASE() AS db")
            .fetch_one(&pool)
            .await?;
        let server_version: String = row.try_get("ver").unwrap_or_else(|_| "unknown".into());
        let database_name: String = row
            .try_get::<Option<String>, _>("db")
            .ok()
            .flatten()
            .unwrap_or_else(|| "unknown".into());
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
        let db = status.database_name.clone();
        let mut schema = DatabaseSchema {
            engine: DatabaseEngine::Mysql,
            database_name: db.clone(),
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
                c.TABLE_SCHEMA,
                c.TABLE_NAME,
                c.COLUMN_NAME,
                CAST(c.ORDINAL_POSITION AS SIGNED) AS ordinal,
                c.DATA_TYPE,
                CAST(c.CHARACTER_MAXIMUM_LENGTH AS SIGNED) AS max_length,
                CAST(c.NUMERIC_PRECISION AS SIGNED) AS prec,
                CAST(c.NUMERIC_SCALE AS SIGNED) AS scale,
                (c.IS_NULLABLE = 'YES') AS nullable,
                c.COLUMN_DEFAULT,
                (c.EXTRA LIKE '%auto_increment%') AS is_identity
            FROM information_schema.COLUMNS c
            JOIN information_schema.TABLES t
              ON c.TABLE_SCHEMA = t.TABLE_SCHEMA AND c.TABLE_NAME = t.TABLE_NAME
            WHERE c.TABLE_SCHEMA = ? AND t.TABLE_TYPE = 'BASE TABLE'
            ORDER BY c.TABLE_NAME, c.ORDINAL_POSITION
            "#,
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;

        for row in col_rows {
            let sname: String = row.try_get("TABLE_SCHEMA")?;
            let tname: String = row.try_get("TABLE_NAME")?;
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
                name: row.try_get("COLUMN_NAME")?,
                ordinal: row.try_get::<i64, _>("ordinal").unwrap_or(0) as i32,
                data_type: row.try_get("DATA_TYPE")?,
                max_length: row.try_get::<Option<i64>, _>("max_length").ok().flatten().map(|v| v as i32),
                precision: row.try_get::<Option<i64>, _>("prec").ok().flatten().map(|v| v as u8),
                scale: row.try_get::<Option<i64>, _>("scale").ok().flatten().map(|v| v as u8),
                nullable: row.try_get::<i64, _>("nullable").unwrap_or(1) != 0,
                default_value: row.try_get("COLUMN_DEFAULT").ok(),
                is_identity: row.try_get::<i64, _>("is_identity").unwrap_or(0) != 0,
            });
        }

        // 2. Indexes & Primary Keys
        let idx_rows = sqlx::query(
            r#"
            SELECT
                TABLE_SCHEMA,
                TABLE_NAME,
                INDEX_NAME,
                NON_UNIQUE,
                COLUMN_NAME
            FROM information_schema.STATISTICS
            WHERE TABLE_SCHEMA = ?
            ORDER BY TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX
            "#,
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;

        let mut idx_map: BTreeMap<(String, String, String), IndexDef> = BTreeMap::new();
        for row in idx_rows {
            let sname: String = row.try_get("TABLE_SCHEMA")?;
            let tname: String = row.try_get("TABLE_NAME")?;
            let iname: String = row.try_get("INDEX_NAME")?;
            let col: String = row.try_get("COLUMN_NAME")?;
            let non_unique: i64 = row.try_get("NON_UNIQUE").unwrap_or(1);

            if iname == "PRIMARY" {
                if let Some(tbl) = table_map.get_mut(&(sname, tname)) {
                    let pk = tbl.primary_key.get_or_insert_with(|| PrimaryKeyDef {
                        name: "PRIMARY".into(),
                        columns: Vec::new(),
                    });
                    pk.columns.push(col);
                }
            } else {
                let entry = idx_map
                    .entry((sname.clone(), tname.clone(), iname.clone()))
                    .or_insert_with(|| IndexDef {
                        schema: sname,
                        table_name: tname,
                        name: iname,
                        is_unique: non_unique == 0,
                        is_clustered: false,
                        key_columns: Vec::new(),
                        included_columns: Vec::new(),
                        filter_definition: None,
                    });
                entry.key_columns.push(IndexColumn {
                    name: col,
                    descending: false,
                });
            }
        }
        schema.indexes = idx_map.into_values().collect();

        // 3. Foreign keys
        let fk_rows = sqlx::query(
            r#"
            SELECT
                kcu.TABLE_SCHEMA,
                kcu.TABLE_NAME,
                kcu.CONSTRAINT_NAME,
                kcu.COLUMN_NAME,
                kcu.REFERENCED_TABLE_SCHEMA,
                kcu.REFERENCED_TABLE_NAME,
                kcu.REFERENCED_COLUMN_NAME,
                rc.DELETE_RULE,
                rc.UPDATE_RULE
            FROM information_schema.KEY_COLUMN_USAGE kcu
            JOIN information_schema.REFERENTIAL_CONSTRAINTS rc
              ON kcu.CONSTRAINT_SCHEMA = rc.CONSTRAINT_SCHEMA
             AND kcu.CONSTRAINT_NAME = rc.CONSTRAINT_NAME
            WHERE kcu.TABLE_SCHEMA = ? AND kcu.REFERENCED_TABLE_NAME IS NOT NULL
            ORDER BY kcu.TABLE_NAME, kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION
            "#,
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;

        let mut fk_map: BTreeMap<(String, String, String), ForeignKeyDef> = BTreeMap::new();
        for row in fk_rows {
            let sname: String = row.try_get("TABLE_SCHEMA")?;
            let tname: String = row.try_get("TABLE_NAME")?;
            let fkname: String = row.try_get("CONSTRAINT_NAME")?;
            let entry = fk_map
                .entry((sname, tname, fkname.clone()))
                .or_insert_with(|| ForeignKeyDef {
                    name: fkname,
                    columns: Vec::new(),
                    referenced_schema: row.try_get("REFERENCED_TABLE_SCHEMA").unwrap_or_default(),
                    referenced_table: row.try_get("REFERENCED_TABLE_NAME").unwrap_or_default(),
                    referenced_columns: Vec::new(),
                    on_delete: row.try_get("DELETE_RULE").unwrap_or_else(|_| "RESTRICT".into()),
                    on_update: row.try_get("UPDATE_RULE").unwrap_or_else(|_| "RESTRICT".into()),
                });
            entry.columns.push(row.try_get("COLUMN_NAME")?);
            entry.referenced_columns.push(row.try_get("REFERENCED_COLUMN_NAME")?);
        }
        for ((s, t, _), fk) in fk_map {
            if let Some(tbl) = table_map.get_mut(&(s, t)) {
                tbl.foreign_keys.push(fk);
            }
        }
        schema.tables = table_map.into_values().collect();

        // 4. Views
        let view_rows = sqlx::query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;
        for row in view_rows {
            let def: Option<String> = row.try_get("VIEW_DEFINITION").ok();
            schema.views.push(ProgrammableObject {
                schema: row.try_get("TABLE_SCHEMA")?,
                name: row.try_get("TABLE_NAME")?,
                definition_accessible: def.is_some(),
                definition: def,
                parameters: vec![],
                options: BTreeMap::new(),
            });
        }

        // 5. Procedures & Functions
        let rout_rows = sqlx::query(
            "SELECT ROUTINE_SCHEMA, ROUTINE_NAME, ROUTINE_TYPE, ROUTINE_DEFINITION FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME",
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;
        for row in rout_rows {
            let rtype: String = row.try_get("ROUTINE_TYPE")?;
            let def: Option<String> = row.try_get("ROUTINE_DEFINITION").ok();
            let obj = ProgrammableObject {
                schema: row.try_get("ROUTINE_SCHEMA")?,
                name: row.try_get("ROUTINE_NAME")?,
                definition_accessible: def.is_some(),
                definition: def,
                parameters: vec![],
                options: BTreeMap::new(),
            };
            if rtype.eq_ignore_ascii_case("PROCEDURE") {
                schema.procedures.push(obj);
            } else {
                schema.functions.push(obj);
            }
        }

        // 6. Triggers
        let trig_rows = sqlx::query(
            "SELECT TRIGGER_SCHEMA, EVENT_OBJECT_TABLE, TRIGGER_NAME, ACTION_STATEMENT FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME",
        )
        .bind(&db)
        .fetch_all(&pool)
        .await?;
        for row in trig_rows {
            let def: Option<String> = row.try_get("ACTION_STATEMENT").ok();
            schema.triggers.push(TriggerDef {
                schema: row.try_get("TRIGGER_SCHEMA")?,
                table_name: row.try_get("EVENT_OBJECT_TABLE")?,
                name: row.try_get("TRIGGER_NAME")?,
                is_disabled: false,
                is_instead_of: false,
                definition_accessible: def.is_some(),
                definition: def,
            });
        }

        schema.sort_deterministic();
        Ok(schema)
    }
}

#[async_trait]
impl DatabaseApplier for MysqlInspector {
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
