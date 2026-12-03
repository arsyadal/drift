use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration file not found at '{0}'. Run `drift init` to create one.")]
    NotFound(String),
    #[error("failed to read configuration file '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse drift.toml: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("unknown environment '{0}' in drift.toml")]
    UnknownEnvironment(String),
    #[error("environment variable '{0}' is not set (required by environment '{1}')")]
    MissingEnvVar(String, String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftConfig {
    pub project: ProjectConfig,
    #[serde(default)]
    pub environments: BTreeMap<String, EnvironmentConfig>,
    #[serde(default)]
    pub diff: DiffPolicy,
    #[serde(default)]
    pub safety: SafetyPolicy,
    #[serde(default)]
    pub data: DataConfig,
    #[serde(default)]
    pub mappings: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentConfig {
    pub driver: String,
    pub url_env: String,
    #[serde(default)]
    pub protected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffPolicy {
    #[serde(default = "default_true")]
    pub ignore_whitespace: bool,
    #[serde(default)]
    pub ignore_comments: bool,
    #[serde(default = "default_true")]
    pub ignore_object_modified_date: bool,
}

impl Default for DiffPolicy {
    fn default() -> Self {
        Self {
            ignore_whitespace: true,
            ignore_comments: false,
            ignore_object_modified_date: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyPolicy {
    #[serde(default = "default_true")]
    pub read_only: bool,
    #[serde(default)]
    pub allow_destructive: bool,
    #[serde(default)]
    pub allow_production_apply: bool,
    #[serde(default = "default_timeout")]
    pub query_timeout_seconds: u64,
    #[serde(default = "default_true")]
    pub verify_tls: bool,
}

impl Default for SafetyPolicy {
    fn default() -> Self {
        Self {
            read_only: true,
            allow_destructive: false,
            allow_production_apply: false,
            query_timeout_seconds: 60,
            verify_tls: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataConfig {
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
    #[serde(default)]
    pub include_values_in_report: bool,
}

impl Default for DataConfig {
    fn default() -> Self {
        Self {
            batch_size: 10_000,
            include_values_in_report: false,
        }
    }
}

impl DriftConfig {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Err(ConfigError::NotFound(path.display().to_string()));
        }
        let content = std::fs::read_to_string(path).map_err(|e| ConfigError::Io {
            path: path.display().to_string(),
            source: e,
        })?;
        let config: DriftConfig = toml::from_str(&content)?;
        Ok(config)
    }

    pub fn environment(&self, name: &str) -> Result<&EnvironmentConfig, ConfigError> {
        self.environments
            .get(name)
            .ok_or_else(|| ConfigError::UnknownEnvironment(name.to_string()))
    }

    /// Resolves the database connection string from the configured environment variable.
    /// Never returns or logs the secret value in error messages.
    pub fn resolve_connection_url(&self, env_name: &str) -> Result<String, ConfigError> {
        let env_cfg = self.environment(env_name)?;
        std::env::var(&env_cfg.url_env)
            .map_err(|_| ConfigError::MissingEnvVar(env_cfg.url_env.clone(), env_name.to_string()))
    }

    /// Looks up environment-specific string mappings for a given source->target pair, e.g. `dev_to_prod`.
    pub fn mappings_for(&self, source: &str, target: &str) -> BTreeMap<String, String> {
        let key = format!("{source}_to_{target}");
        self.mappings.get(&key).cloned().unwrap_or_default()
    }

    pub fn default_template(project_name: &str) -> String {
        format!(
            r#"[project]
name = "{project_name}"

[environments.dev]
driver = "mssql"
url_env = "DRIFT_DEV_URL"
protected = false

[environments.qas]
driver = "mssql"
url_env = "DRIFT_QAS_URL"
protected = false

[environments.prod]
driver = "mssql"
url_env = "DRIFT_PROD_URL"
protected = true

[diff]
ignore_whitespace = true
ignore_comments = false
ignore_object_modified_date = true

[safety]
read_only = true
allow_destructive = false
allow_production_apply = false
query_timeout_seconds = 60
verify_tls = true

[data]
batch_size = 10000
include_values_in_report = false
"#
        )
    }
}

fn default_true() -> bool {
    true
}

fn default_timeout() -> u64 {
    60
}

fn default_batch_size() -> usize {
    10_000
}
