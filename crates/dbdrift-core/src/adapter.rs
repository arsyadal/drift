use crate::model::DatabaseSchema;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionStatus {
    pub connected: bool,
    pub server_version: String,
    pub database_name: String,
    pub has_view_definition: bool,
    pub warnings: Vec<String>,
}

/// Read-only metadata inspection trait implemented by every database engine adapter.
#[async_trait]
pub trait DatabaseInspector: Send + Sync {
    async fn test_connection(&self) -> anyhow::Result<ConnectionStatus>;
    async fn inspect_schema(&self) -> anyhow::Result<DatabaseSchema>;
}

/// Opt-in execution trait used exclusively by `drift apply` for controlled non-production apply.
/// Kept completely separate from `DatabaseInspector` so read-only commands cannot perform writes.
#[async_trait]
pub trait DatabaseApplier: Send + Sync {
    async fn execute_batch(&self, statements: &[String]) -> anyhow::Result<usize>;
}
