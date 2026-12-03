use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use dbdrift_core::adapter::{ConnectionStatus, DatabaseApplier, DatabaseInspector};
use dbdrift_core::config::SafetyPolicy;
use dbdrift_core::model::{
    AgentJobDef, AgentJobScheduleDef, AgentJobStepDef, ColumnDef, ConstraintDef, DatabaseEngine,
    DatabaseSchema, ForeignKeyDef, IndexColumn, IndexDef, ParameterDef, PrimaryKeyDef,
    ProgrammableObject, SequenceDef, TableDef, TriggerDef,
};
use dbdrift_data::{DataDiffSpec, DataReader, DataRow, ReadConsistency};
use std::collections::BTreeMap;
use std::time::Duration;
use tiberius::{Client, ColumnData, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

pub struct MssqlInspector {
    connection_string: String,
    safety: SafetyPolicy,
}

impl MssqlInspector {
    pub fn new(connection_string: String, safety: SafetyPolicy) -> Self {
        Self {
            connection_string,
            safety,
        }
    }

    async fn connect(&self) -> Result<Client<Compat<TcpStream>>> {
        let mut config = Config::from_ado_string(&self.connection_string)
            .map_err(|e| anyhow!("invalid SQL Server connection string format: {e}"))?;

        if self.safety.verify_tls {
            config.encryption(EncryptionLevel::Required);
        } else {
            config.trust_cert();
        }

        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);
        let addr = config.get_addr();

        let tcp = tokio::time::timeout(timeout, TcpStream::connect(addr))
            .await
            .context("timed out connecting to SQL Server host")?
            .context("failed to establish TCP connection to SQL Server")?;
        tcp.set_nodelay(true)?;

        let client = tokio::time::timeout(timeout, Client::connect(config, tcp.compat_write()))
            .await
            .context("timed out during SQL Server TDS handshake")?
            .map_err(|e| anyhow!("SQL Server authentication or TLS handshake failed: {e}"))?;

        Ok(client)
    }

    async fn inspect_agent_jobs(
        &self,
        client: &mut Client<Compat<TcpStream>>,
        timeout: Duration,
    ) -> (Vec<AgentJobDef>, Option<String>) {
        let jobs_sql = r#"
            SELECT
                j.name AS job_name,
                CAST(j.enabled AS BIT) AS is_enabled,
                j.description,
                CAST(s.step_id AS INT) AS step_id,
                s.step_name,
                s.subsystem,
                s.database_name,
                s.command
            FROM msdb.dbo.sysjobs j
            LEFT JOIN msdb.dbo.sysjobsteps s ON j.job_id = s.job_id
            ORDER BY j.name, s.step_id
        "#;

        let rows = {
            let stream = match tokio::time::timeout(timeout, client.simple_query(jobs_sql)).await {
                Ok(Ok(s)) => s,
                Ok(Err(_)) => {
                    return (
                        Vec::new(),
                        Some(
                            "Skipping SQL Server Agent Jobs: principal lacks read permission on msdb.dbo.sysjobs."
                                .to_string(),
                        ),
                    );
                }
                Err(_) => {
                    return (
                        Vec::new(),
                        Some("Timed out inspecting msdb SQL Server Agent Jobs.".to_string()),
                    );
                }
            };

            match stream.into_first_result().await {
                Ok(r) => r,
                Err(_) => {
                    return (
                        Vec::new(),
                        Some("Could not read SQL Server Agent Jobs from msdb.".to_string()),
                    );
                }
            }
        };

        let mut job_map: BTreeMap<String, AgentJobDef> = BTreeMap::new();
        for row in rows {
            let job_name = row.get::<&str, _>("job_name").unwrap_or_default().to_string();
            let entry = job_map.entry(job_name.clone()).or_insert_with(|| AgentJobDef {
                name: job_name,
                enabled: row.get::<bool, _>("is_enabled").unwrap_or(false),
                description: row.get::<&str, _>("description").map(ToString::to_string),
                steps: Vec::new(),
                schedules: Vec::new(),
                accessible: true,
            });
            if let Some(step_id) = row.get::<i32, _>("step_id") {
                entry.steps.push(AgentJobStepDef {
                    step_id,
                    step_name: row.get::<&str, _>("step_name").unwrap_or_default().to_string(),
                    subsystem: row.get::<&str, _>("subsystem").unwrap_or("TSQL").to_string(),
                    database_name: row.get::<&str, _>("database_name").map(ToString::to_string),
                    command: row.get::<&str, _>("command").unwrap_or_default().to_string(),
                });
            }
        }

        // Job schedules (best effort if readable)
        let sched_sql = r#"
            SELECT
                j.name AS job_name,
                sc.name AS sched_name,
                CAST(sc.enabled AS BIT) AS is_enabled,
                CAST(sc.freq_type AS INT) AS freq_type,
                CAST(sc.freq_interval AS INT) AS freq_interval,
                CAST(sc.active_start_time AS INT) AS active_start_time
            FROM msdb.dbo.sysjobs j
            INNER JOIN msdb.dbo.sysjobschedules js ON j.job_id = js.job_id
            INNER JOIN msdb.dbo.sysschedules sc ON js.schedule_id = sc.schedule_id
            ORDER BY j.name, sc.name
        "#;
        if let Ok(Ok(stream)) = tokio::time::timeout(timeout, client.simple_query(sched_sql)).await {
            if let Ok(srows) = stream.into_first_result().await {
                for row in srows {
                    let jname = row.get::<&str, _>("job_name").unwrap_or_default();
                    if let Some(job) = job_map.get_mut(jname) {
                        job.schedules.push(AgentJobScheduleDef {
                            name: row.get::<&str, _>("sched_name").unwrap_or_default().to_string(),
                            enabled: row.get::<bool, _>("is_enabled").unwrap_or(false),
                            freq_type: row.get::<i32, _>("freq_type").unwrap_or(0),
                            freq_interval: row.get::<i32, _>("freq_interval").unwrap_or(0),
                            active_start_time: row.get::<i32, _>("active_start_time").unwrap_or(0),
                        });
                    }
                }
            }
        }

        (job_map.into_values().collect(), None)
    }
}

#[async_trait]
impl DatabaseInspector for MssqlInspector {
    async fn test_connection(&self) -> Result<ConnectionStatus> {
        let mut client = self.connect().await?;
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);

        let query = r#"
            SELECT
                CAST(@@VERSION AS NVARCHAR(4000)) AS server_version,
                CAST(DB_NAME() AS NVARCHAR(256)) AS database_name,
                CAST(ISNULL(HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'VIEW DEFINITION'), 0) AS INT) AS has_view_def
        "#;

        let stream = tokio::time::timeout(timeout, client.simple_query(query))
            .await
            .context("timed out checking SQL Server permissions")??;
        let row = stream
            .into_row()
            .await?
            .ok_or_else(|| anyhow!("no response returned from SQL Server"))?;

        let server_version = row
            .get::<&str, _>("server_version")
            .unwrap_or("unknown")
            .lines()
            .next()
            .unwrap_or("unknown")
            .to_string();
        let database_name = row
            .get::<&str, _>("database_name")
            .unwrap_or("unknown")
            .to_string();
        let has_view_definition = row.get::<i32, _>("has_view_def").unwrap_or(0) == 1;

        let mut warnings = Vec::new();
        if !has_view_definition {
            warnings.push(
                "Principal lacks DATABASE VIEW DEFINITION permission; programmable object definitions may be reported as UNKNOWN."
                    .to_string(),
            );
        }

        Ok(ConnectionStatus {
            connected: true,
            server_version,
            database_name,
            has_view_definition,
            warnings,
        })
    }

    async fn inspect_schema(&self) -> Result<DatabaseSchema> {
        let mut client = self.connect().await?;
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);

        let status = self.test_connection().await?;
        let mut schema = DatabaseSchema {
            engine: DatabaseEngine::Mssql,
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

        // 1. Tables and columns
        let mut table_map: BTreeMap<(String, String), TableDef> = BTreeMap::new();
        let cols_sql = r#"
            SELECT
                s.name AS schema_name,
                t.name AS table_name,
                c.name AS column_name,
                CAST(c.column_id AS INT) AS ordinal,
                ty.name AS data_type,
                CAST(c.max_length AS INT) AS max_length,
                CAST(c.precision AS INT) AS precision_val,
                CAST(c.scale AS INT) AS scale_val,
                c.is_nullable,
                c.is_identity,
                dc.definition AS default_value
            FROM sys.tables t
            INNER JOIN sys.schemas s ON t.schema_id = s.schema_id
            INNER JOIN sys.columns c ON t.object_id = c.object_id
            INNER JOIN sys.types ty ON c.user_type_id = ty.user_type_id
            LEFT JOIN sys.default_constraints dc ON c.default_object_id = dc.object_id
            WHERE t.is_ms_shipped = 0
            ORDER BY s.name, t.name, c.column_id
        "#;
        let rows = tokio::time::timeout(timeout, client.simple_query(cols_sql))
            .await
            .context("timed out inspecting tables/columns")??
            .into_first_result()
            .await?;

        for row in rows {
            let schema_name = row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string();
            let table_name = row.get::<&str, _>("table_name").unwrap_or_default().to_string();
            let entry = table_map
                .entry((schema_name.clone(), table_name.clone()))
                .or_insert_with(|| TableDef {
                    schema: schema_name,
                    name: table_name,
                    columns: Vec::new(),
                    primary_key: None,
                    foreign_keys: Vec::new(),
                    constraints: Vec::new(),
                });
            entry.columns.push(ColumnDef {
                name: row.get::<&str, _>("column_name").unwrap_or_default().to_string(),
                ordinal: row.get::<i32, _>("ordinal").unwrap_or(0),
                data_type: row.get::<&str, _>("data_type").unwrap_or_default().to_string(),
                max_length: row.get::<i32, _>("max_length"),
                precision: row.get::<i32, _>("precision_val").map(|v| v as u8),
                scale: row.get::<i32, _>("scale_val").map(|v| v as u8),
                nullable: row.get::<bool, _>("is_nullable").unwrap_or(true),
                default_value: row.get::<&str, _>("default_value").map(ToString::to_string),
                is_identity: row.get::<bool, _>("is_identity").unwrap_or(false),
            });
        }

        // 2. Indexes & Primary Keys
        let idx_sql = r#"
            SELECT
                s.name AS schema_name,
                t.name AS table_name,
                i.name AS index_name,
                i.is_primary_key,
                i.is_unique,
                CASE WHEN i.type = 1 THEN CAST(1 AS BIT) ELSE CAST(0 AS BIT) END AS is_clustered,
                i.filter_definition,
                c.name AS column_name,
                ic.is_descending_key,
                ic.is_included_column,
                CAST(ic.key_ordinal AS INT) AS key_ordinal
            FROM sys.indexes i
            INNER JOIN sys.tables t ON i.object_id = t.object_id
            INNER JOIN sys.schemas s ON t.schema_id = s.schema_id
            INNER JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id
            INNER JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id
            WHERE t.is_ms_shipped = 0 AND i.name IS NOT NULL
            ORDER BY s.name, t.name, i.name, ic.is_included_column, ic.key_ordinal
        "#;
        let idx_rows = tokio::time::timeout(timeout, client.simple_query(idx_sql))
            .await
            .context("timed out inspecting indexes")??
            .into_first_result()
            .await?;

        let mut idx_map: BTreeMap<(String, String, String), IndexDef> = BTreeMap::new();
        for row in idx_rows {
            let schema_name = row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string();
            let table_name = row.get::<&str, _>("table_name").unwrap_or_default().to_string();
            let index_name = row.get::<&str, _>("index_name").unwrap_or_default().to_string();
            let is_pk = row.get::<bool, _>("is_primary_key").unwrap_or(false);
            let col_name = row.get::<&str, _>("column_name").unwrap_or_default().to_string();
            let is_desc = row.get::<bool, _>("is_descending_key").unwrap_or(false);
            let is_included = row.get::<bool, _>("is_included_column").unwrap_or(false);

            if is_pk {
                if let Some(table) = table_map.get_mut(&(schema_name, table_name)) {
                    let pk = table.primary_key.get_or_insert_with(|| PrimaryKeyDef {
                        name: index_name,
                        columns: Vec::new(),
                    });
                    if !is_included {
                        pk.columns.push(col_name);
                    }
                }
            } else {
                let entry = idx_map
                    .entry((schema_name.clone(), table_name.clone(), index_name.clone()))
                    .or_insert_with(|| IndexDef {
                        schema: schema_name,
                        table_name,
                        name: index_name,
                        is_unique: row.get::<bool, _>("is_unique").unwrap_or(false),
                        is_clustered: row.get::<bool, _>("is_clustered").unwrap_or(false),
                        key_columns: Vec::new(),
                        included_columns: Vec::new(),
                        filter_definition: row
                            .get::<&str, _>("filter_definition")
                            .map(ToString::to_string),
                    });
                if is_included {
                    entry.included_columns.push(col_name);
                } else {
                    entry.key_columns.push(IndexColumn {
                        name: col_name,
                        descending: is_desc,
                    });
                }
            }
        }
        schema.indexes = idx_map.into_values().collect();

        // 3. Foreign keys
        let fk_sql = r#"
            SELECT
                s.name AS schema_name,
                tp.name AS table_name,
                fk.name AS fk_name,
                cp.name AS parent_col,
                sr.name AS ref_schema,
                tr.name AS ref_table,
                cr.name AS ref_col,
                fk.delete_referential_action_desc AS on_delete,
                fk.update_referential_action_desc AS on_update
            FROM sys.foreign_keys fk
            INNER JOIN sys.tables tp ON fk.parent_object_id = tp.object_id
            INNER JOIN sys.schemas s ON tp.schema_id = s.schema_id
            INNER JOIN sys.tables tr ON fk.referenced_object_id = tr.object_id
            INNER JOIN sys.schemas sr ON tr.schema_id = sr.schema_id
            INNER JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id
            INNER JOIN sys.columns cp ON fkc.parent_object_id = cp.object_id AND fkc.parent_column_id = cp.column_id
            INNER JOIN sys.columns cr ON fkc.referenced_object_id = cr.object_id AND fkc.referenced_column_id = cr.column_id
            WHERE tp.is_ms_shipped = 0
            ORDER BY s.name, tp.name, fk.name, fkc.constraint_column_id
        "#;
        let fk_rows = tokio::time::timeout(timeout, client.simple_query(fk_sql))
            .await
            .context("timed out inspecting foreign keys")??
            .into_first_result()
            .await?;

        let mut fk_map: BTreeMap<(String, String, String), ForeignKeyDef> = BTreeMap::new();
        for row in fk_rows {
            let schema_name = row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string();
            let table_name = row.get::<&str, _>("table_name").unwrap_or_default().to_string();
            let fk_name = row.get::<&str, _>("fk_name").unwrap_or_default().to_string();
            let entry = fk_map
                .entry((schema_name, table_name, fk_name.clone()))
                .or_insert_with(|| ForeignKeyDef {
                    name: fk_name,
                    columns: Vec::new(),
                    referenced_schema: row.get::<&str, _>("ref_schema").unwrap_or("dbo").to_string(),
                    referenced_table: row.get::<&str, _>("ref_table").unwrap_or_default().to_string(),
                    referenced_columns: Vec::new(),
                    on_delete: row.get::<&str, _>("on_delete").unwrap_or("NO_ACTION").to_string(),
                    on_update: row.get::<&str, _>("on_update").unwrap_or("NO_ACTION").to_string(),
                });
            entry
                .columns
                .push(row.get::<&str, _>("parent_col").unwrap_or_default().to_string());
            entry
                .referenced_columns
                .push(row.get::<&str, _>("ref_col").unwrap_or_default().to_string());
        }
        for ((schema_name, table_name, _), fk) in fk_map {
            if let Some(table) = table_map.get_mut(&(schema_name, table_name)) {
                table.foreign_keys.push(fk);
            }
        }

        // 4. Check constraints
        let cc_sql = r#"
            SELECT
                s.name AS schema_name,
                t.name AS table_name,
                cc.name AS constraint_name,
                cc.definition
            FROM sys.check_constraints cc
            INNER JOIN sys.tables t ON cc.parent_object_id = t.object_id
            INNER JOIN sys.schemas s ON t.schema_id = s.schema_id
            WHERE t.is_ms_shipped = 0
            ORDER BY s.name, t.name, cc.name
        "#;
        let cc_rows = tokio::time::timeout(timeout, client.simple_query(cc_sql))
            .await
            .context("timed out inspecting check constraints")??
            .into_first_result()
            .await?;

        for row in cc_rows {
            let schema_name = row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string();
            let table_name = row.get::<&str, _>("table_name").unwrap_or_default().to_string();
            if let Some(table) = table_map.get_mut(&(schema_name, table_name)) {
                table.constraints.push(ConstraintDef {
                    name: row.get::<&str, _>("constraint_name").unwrap_or_default().to_string(),
                    kind: "CHECK".to_string(),
                    definition: row.get::<&str, _>("definition").unwrap_or_default().to_string(),
                });
            }
        }

        schema.tables = table_map.into_values().collect();

        // 5. Stored procedures, Views, Functions + module options via sys.sql_modules
        let prog_sql = r#"
            SELECT
                s.name AS schema_name,
                o.name AS object_name,
                RTRIM(o.type) AS object_type,
                m.definition,
                m.uses_ansi_nulls,
                m.uses_quoted_identifier
            FROM sys.objects o
            INNER JOIN sys.schemas s ON o.schema_id = s.schema_id
            LEFT JOIN sys.sql_modules m ON o.object_id = m.object_id
            WHERE o.is_ms_shipped = 0
              AND o.type IN ('P', 'V', 'FN', 'IF', 'TF')
            ORDER BY o.type, s.name, o.name
        "#;
        let prog_rows = tokio::time::timeout(timeout, client.simple_query(prog_sql))
            .await
            .context("timed out inspecting programmable objects")??
            .into_first_result()
            .await?;

        // Parameters for procedures and functions
        let param_sql = r#"
            SELECT
                s.name AS schema_name,
                o.name AS object_name,
                p.name AS param_name,
                CAST(p.parameter_id AS INT) AS ordinal,
                ty.name AS data_type,
                CAST(p.max_length AS INT) AS max_length,
                p.is_output
            FROM sys.parameters p
            INNER JOIN sys.objects o ON p.object_id = o.object_id
            INNER JOIN sys.schemas s ON o.schema_id = s.schema_id
            INNER JOIN sys.types ty ON p.user_type_id = ty.user_type_id
            WHERE o.is_ms_shipped = 0 AND p.parameter_id > 0
            ORDER BY s.name, o.name, p.parameter_id
        "#;
        let mut param_map: BTreeMap<(String, String), Vec<ParameterDef>> = BTreeMap::new();
        if let Ok(Ok(stream)) = tokio::time::timeout(timeout, client.simple_query(param_sql)).await {
            if let Ok(prows) = stream.into_first_result().await {
                for row in prows {
                    let key = (
                        row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string(),
                        row.get::<&str, _>("object_name").unwrap_or_default().to_string(),
                    );
                    param_map.entry(key).or_default().push(ParameterDef {
                        name: row.get::<&str, _>("param_name").unwrap_or_default().to_string(),
                        ordinal: row.get::<i32, _>("ordinal").unwrap_or(0),
                        data_type: row.get::<&str, _>("data_type").unwrap_or_default().to_string(),
                        max_length: row.get::<i32, _>("max_length"),
                        is_output: row.get::<bool, _>("is_output").unwrap_or(false),
                    });
                }
            }
        }

        for row in prog_rows {
            let obj_type = row.get::<&str, _>("object_type").unwrap_or_default();
            let schema_name = row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string();
            let obj_name = row.get::<&str, _>("object_name").unwrap_or_default().to_string();
            let definition = row.get::<&str, _>("definition").map(ToString::to_string);
            let mut options = BTreeMap::new();
            if let Some(ansi) = row.get::<bool, _>("uses_ansi_nulls") {
                options.insert("ansi_nulls".to_string(), ansi.to_string());
            }
            if let Some(qi) = row.get::<bool, _>("uses_quoted_identifier") {
                options.insert("quoted_identifier".to_string(), qi.to_string());
            }
            let parameters = param_map
                .remove(&(schema_name.clone(), obj_name.clone()))
                .unwrap_or_default();

            let obj = ProgrammableObject {
                schema: schema_name,
                name: obj_name,
                definition_accessible: definition.is_some(),
                definition,
                parameters,
                options,
            };
            match obj_type {
                "P" => schema.procedures.push(obj),
                "V" => schema.views.push(obj),
                "FN" | "IF" | "TF" => schema.functions.push(obj),
                _ => {}
            }
        }

        // 6. Triggers
        let trig_sql = r#"
            SELECT
                s.name AS schema_name,
                t.name AS table_name,
                tr.name AS trigger_name,
                tr.is_disabled,
                tr.is_instead_of_trigger,
                m.definition
            FROM sys.triggers tr
            INNER JOIN sys.tables t ON tr.parent_id = t.object_id
            INNER JOIN sys.schemas s ON t.schema_id = s.schema_id
            LEFT JOIN sys.sql_modules m ON tr.object_id = m.object_id
            WHERE tr.is_ms_shipped = 0
            ORDER BY s.name, t.name, tr.name
        "#;
        let trig_rows = tokio::time::timeout(timeout, client.simple_query(trig_sql))
            .await
            .context("timed out inspecting triggers")??
            .into_first_result()
            .await?;

        for row in trig_rows {
            let definition = row.get::<&str, _>("definition").map(ToString::to_string);
            schema.triggers.push(TriggerDef {
                schema: row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string(),
                table_name: row.get::<&str, _>("table_name").unwrap_or_default().to_string(),
                name: row.get::<&str, _>("trigger_name").unwrap_or_default().to_string(),
                is_disabled: row.get::<bool, _>("is_disabled").unwrap_or(false),
                is_instead_of: row.get::<bool, _>("is_instead_of_trigger").unwrap_or(false),
                definition_accessible: definition.is_some(),
                definition,
            });
        }

        // 7. Sequences
        let seq_sql = r#"
            SELECT
                s.name AS schema_name,
                seq.name AS sequence_name,
                ty.name AS data_type,
                CAST(seq.start_value AS NVARCHAR(64)) AS start_value,
                CAST(seq.increment AS NVARCHAR(64)) AS increment_val,
                seq.is_cycling
            FROM sys.sequences seq
            INNER JOIN sys.schemas s ON seq.schema_id = s.schema_id
            INNER JOIN sys.types ty ON seq.user_type_id = ty.user_type_id
            WHERE seq.is_ms_shipped = 0
            ORDER BY s.name, seq.name
        "#;
        let seq_rows = tokio::time::timeout(timeout, client.simple_query(seq_sql))
            .await
            .context("timed out inspecting sequences")??
            .into_first_result()
            .await?;

        for row in seq_rows {
            schema.sequences.push(SequenceDef {
                schema: row.get::<&str, _>("schema_name").unwrap_or("dbo").to_string(),
                name: row.get::<&str, _>("sequence_name").unwrap_or_default().to_string(),
                data_type: row.get::<&str, _>("data_type").unwrap_or_default().to_string(),
                start_value: row.get::<&str, _>("start_value").unwrap_or("1").to_string(),
                increment: row.get::<&str, _>("increment_val").unwrap_or("1").to_string(),
                is_cycling: row.get::<bool, _>("is_cycling").unwrap_or(false),
            });
        }

        // 8. SQL Server Agent Jobs (optional, requires msdb read access)
        let (jobs, job_warn) = self.inspect_agent_jobs(&mut client, timeout).await;
        schema.agent_jobs = jobs;
        if let Some(w) = job_warn {
            schema.warnings.push(w);
        }

        schema.sort_deterministic();
        Ok(schema)
    }
}

#[async_trait]
impl DatabaseApplier for MssqlInspector {
    async fn execute_batch(&self, statements: &[String]) -> Result<usize> {
        let mut client = self.connect().await?;
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);
        let mut executed = 0usize;
        for stmt in statements {
            let trimmed = stmt.trim();
            if trimmed.is_empty() || trimmed.starts_with("--") {
                continue;
            }
            tokio::time::timeout(timeout, client.simple_query(trimmed))
                .await
                .context("timed out executing SQL statement")??
                .into_results()
                .await?;
            executed += 1;
        }
        Ok(executed)
    }
}

fn quote_mssql_ident(part: &str) -> String {
    format!("[{}]", part.replace(']', "]]"))
}

fn quote_mssql_table(table: &str) -> String {
    table
        .split('.')
        .map(quote_mssql_ident)
        .collect::<Vec<_>>()
        .join(".")
}

fn column_data_to_string(data: &ColumnData<'_>) -> Option<String> {
    match data {
        ColumnData::U8(v) => v.map(|x| x.to_string()),
        ColumnData::I16(v) => v.map(|x| x.to_string()),
        ColumnData::I32(v) => v.map(|x| x.to_string()),
        ColumnData::I64(v) => v.map(|x| x.to_string()),
        ColumnData::F32(v) => v.map(|x| x.to_string()),
        ColumnData::F64(v) => v.map(|x| x.to_string()),
        ColumnData::Bit(v) => v.map(|x| x.to_string()),
        ColumnData::String(v) => v.as_ref().map(|x| x.to_string()),
        ColumnData::Guid(v) => v.map(|x| x.to_string()),
        ColumnData::Numeric(v) => v.map(|x| x.to_string()),
        ColumnData::Binary(v) => v
            .as_ref()
            .map(|bytes| bytes.iter().map(|b| format!("{b:02x}")).collect()),
        other => Some(format!("{other:?}")),
    }
}

#[async_trait]
impl DataReader for MssqlInspector {
    fn consistency(&self) -> ReadConsistency {
        ReadConsistency::BestEffortRead
    }

    async fn fetch_chunk(
        &self,
        spec: &DataDiffSpec,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<DataRow>> {
        let mut client = self.connect().await?;
        let timeout = Duration::from_secs(self.safety.query_timeout_seconds);

        let order_by: String = spec
            .key_columns
            .iter()
            .map(|c| format!("{} ASC", quote_mssql_ident(c)))
            .collect::<Vec<_>>()
            .join(", ");

        let where_sql = spec
            .where_clause
            .as_deref()
            .map(|w| format!("WHERE {w}"))
            .unwrap_or_default();

        let sql = format!(
            "SELECT * FROM {} {} ORDER BY {} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
            quote_mssql_table(&spec.table),
            where_sql,
            order_by,
            offset,
            limit
        );

        let rows = tokio::time::timeout(timeout, client.simple_query(sql))
            .await
            .context("timed out fetching SQL Server data chunk")??
            .into_first_result()
            .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut cols = BTreeMap::new();
            let col_names: Vec<String> = row.columns().iter().map(|c| c.name().to_string()).collect();
            for (idx, data) in row.into_iter().enumerate() {
                if let Some(name) = col_names.get(idx) {
                    cols.insert(name.clone(), column_data_to_string(&data));
                }
            }
            let key: Vec<String> = spec
                .key_columns
                .iter()
                .map(|k| cols.get(k).cloned().flatten().unwrap_or_default())
                .collect();
            out.push(DataRow { key, columns: cols });
        }

        Ok(out)
    }
}
