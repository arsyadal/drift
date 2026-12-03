use crate::model::DatabaseSchema;
use crate::DRIFT_VERSION;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use thiserror::Error;

pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("failed to read or write snapshot '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to serialize/deserialize snapshot JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("snapshot checksum mismatch for '{path}' (expected {expected}, got {actual})")]
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaSnapshot {
    pub format_version: u32,
    pub drift_version: String,
    pub environment: String,
    pub created_at: DateTime<Utc>,
    pub sha256: String,
    pub schema: DatabaseSchema,
}

impl SchemaSnapshot {
    pub fn new(environment: impl Into<String>, mut schema: DatabaseSchema) -> Result<Self, SnapshotError> {
        schema.sort_deterministic();
        let sha256 = compute_schema_hash(&schema)?;
        Ok(Self {
            format_version: SNAPSHOT_FORMAT_VERSION,
            drift_version: DRIFT_VERSION.to_string(),
            environment: environment.into(),
            created_at: Utc::now(),
            sha256,
            schema,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), SnapshotError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| SnapshotError::Io {
                    path: path.display().to_string(),
                    source: e,
                })?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json).map_err(|e| SnapshotError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, SnapshotError> {
        let content = std::fs::read_to_string(path).map_err(|e| SnapshotError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        let snapshot: SchemaSnapshot = serde_json::from_str(&content)?;
        if !snapshot.sha256.is_empty() {
            let actual = compute_schema_hash(&snapshot.schema)?;
            if actual != snapshot.sha256 {
                return Err(SnapshotError::ChecksumMismatch {
                    path: path.display().to_string(),
                    expected: snapshot.sha256,
                    actual,
                });
            }
        }
        Ok(snapshot)
    }
}

pub fn compute_schema_hash(schema: &DatabaseSchema) -> Result<String, SnapshotError> {
    let mut normalized = schema.clone();
    normalized.sort_deterministic();
    let bytes = serde_json::to_vec(&normalized)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}
