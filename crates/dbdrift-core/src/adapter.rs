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

#[async_trait]
pub trait DatabaseInspector: Send + Sync {
    async fn test_connection(&self) -> anyhow::Result<ConnectionStatus>;
    async fn inspect_schema(&self) -> anyhow::Result<DatabaseSchema>;
}
