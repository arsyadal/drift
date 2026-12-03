use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Mssql,
    Postgres,
    Mysql,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Table,
    Index,
    Procedure,
    View,
    Function,
    Trigger,
    Sequence,
    AgentJob,
}

impl ObjectKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ObjectKind::Table => "table",
            ObjectKind::Index => "index",
            ObjectKind::Procedure => "procedure",
            ObjectKind::View => "view",
            ObjectKind::Function => "function",
            ObjectKind::Trigger => "trigger",
            ObjectKind::Sequence => "sequence",
            ObjectKind::AgentJob => "agent_job",
        }
    }

    pub fn parse_filter(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "table" | "tables" => Some(ObjectKind::Table),
            "index" | "indexes" | "indices" => Some(ObjectKind::Index),
            "proc" | "procs" | "procedure" | "procedures" => Some(ObjectKind::Procedure),
            "view" | "views" => Some(ObjectKind::View),
            "func" | "funcs" | "function" | "functions" => Some(ObjectKind::Function),
            "trigger" | "triggers" => Some(ObjectKind::Trigger),
            "seq" | "sequence" | "sequences" => Some(ObjectKind::Sequence),
            "job" | "jobs" | "agent_job" | "agent_jobs" | "agent-job" | "agent-jobs" => {
                Some(ObjectKind::AgentJob)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseSchema {
    pub engine: DatabaseEngine,
    pub database_name: String,
    pub inspected_at: DateTime<Utc>,
    #[serde(default)]
    pub tables: Vec<TableDef>,
    #[serde(default)]
    pub indexes: Vec<IndexDef>,
    #[serde(default)]
    pub procedures: Vec<ProgrammableObject>,
    #[serde(default)]
    pub views: Vec<ProgrammableObject>,
    #[serde(default)]
    pub functions: Vec<ProgrammableObject>,
    #[serde(default)]
    pub triggers: Vec<TriggerDef>,
    #[serde(default)]
    pub sequences: Vec<SequenceDef>,
    #[serde(default)]
    pub agent_jobs: Vec<AgentJobDef>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl DatabaseSchema {
    pub fn empty(engine: DatabaseEngine, database_name: impl Into<String>) -> Self {
        Self {
            engine,
            database_name: database_name.into(),
            inspected_at: Utc::now(),
            tables: Vec::new(),
            indexes: Vec::new(),
            procedures: Vec::new(),
            views: Vec::new(),
            functions: Vec::new(),
            triggers: Vec::new(),
            sequences: Vec::new(),
            agent_jobs: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn sort_deterministic(&mut self) {
        self.tables
            .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
        for table in &mut self.tables {
            table.columns.sort_by_key(|c| c.ordinal);
            table.foreign_keys.sort_by(|a, b| a.name.cmp(&b.name));
            table.constraints.sort_by(|a, b| a.name.cmp(&b.name));
        }
        self.indexes.sort_by(|a, b| {
            (&a.schema, &a.table_name, &a.name).cmp(&(&b.schema, &b.table_name, &b.name))
        });
        self.procedures
            .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
        for p in &mut self.procedures {
            p.parameters.sort_by_key(|param| param.ordinal);
        }
        self.views
            .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
        self.functions
            .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
        for f in &mut self.functions {
            f.parameters.sort_by_key(|param| param.ordinal);
        }
        self.triggers.sort_by(|a, b| {
            (&a.schema, &a.table_name, &a.name).cmp(&(&b.schema, &b.table_name, &b.name))
        });
        self.sequences
            .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
        self.agent_jobs.sort_by(|a, b| a.name.cmp(&b.name));
        for job in &mut self.agent_jobs {
            job.steps.sort_by_key(|s| s.step_id);
            job.schedules.sort_by(|a, b| a.name.cmp(&b.name));
        }
    }

    pub fn total_objects(&self) -> usize {
        self.tables.len()
            + self.indexes.len()
            + self.procedures.len()
            + self.views.len()
            + self.functions.len()
            + self.triggers.len()
            + self.sequences.len()
            + self.agent_jobs.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDef {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Option<PrimaryKeyDef>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKeyDef>,
    #[serde(default)]
    pub constraints: Vec<ConstraintDef>,
}

impl TableDef {
    pub fn qualified_name(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    pub ordinal: i32,
    pub data_type: String,
    pub max_length: Option<i32>,
    pub precision: Option<u8>,
    pub scale: Option<u8>,
    pub nullable: bool,
    pub default_value: Option<String>,
    #[serde(default)]
    pub is_identity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimaryKeyDef {
    pub name: String,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKeyDef {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_schema: String,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintDef {
    pub name: String,
    pub kind: String, // CHECK, UNIQUE, DEFAULT
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    pub schema: String,
    pub table_name: String,
    pub name: String,
    pub is_unique: bool,
    pub is_clustered: bool,
    pub key_columns: Vec<IndexColumn>,
    #[serde(default)]
    pub included_columns: Vec<String>,
    pub filter_definition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexColumn {
    pub name: String,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterDef {
    pub name: String,
    pub ordinal: i32,
    pub data_type: String,
    pub max_length: Option<i32>,
    #[serde(default)]
    pub is_output: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgrammableObject {
    pub schema: String,
    pub name: String,
    pub definition: Option<String>,
    #[serde(default = "default_true")]
    pub definition_accessible: bool,
    #[serde(default)]
    pub parameters: Vec<ParameterDef>,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerDef {
    pub schema: String,
    pub table_name: String,
    pub name: String,
    pub is_disabled: bool,
    pub is_instead_of: bool,
    pub definition: Option<String>,
    #[serde(default = "default_true")]
    pub definition_accessible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceDef {
    pub schema: String,
    pub name: String,
    pub data_type: String,
    pub start_value: String,
    pub increment: String,
    pub is_cycling: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentJobDef {
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub steps: Vec<AgentJobStepDef>,
    #[serde(default)]
    pub schedules: Vec<AgentJobScheduleDef>,
    #[serde(default = "default_true")]
    pub accessible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentJobStepDef {
    pub step_id: i32,
    pub step_name: String,
    pub subsystem: String,
    pub database_name: Option<String>,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentJobScheduleDef {
    pub name: String,
    pub enabled: bool,
    pub freq_type: i32,
    pub freq_interval: i32,
    pub active_start_time: i32,
}

fn default_true() -> bool {
    true
}
