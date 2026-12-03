use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DataDiffError {
    #[error("table '{0}' has no primary or unique comparison key configured; row-level diff is unsupported without a deterministic unique key")]
    MissingUniqueKey(String),
    #[error("invalid batch_size ({0}); must be greater than 0")]
    InvalidBatchSize(usize),
    #[error("failed to load data fixture '{path}': {source}")]
    FixtureIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse data fixture JSON: {0}")]
    FixtureJson(#[from] serde_json::Error),
    #[error("table '{0}' not found in data fixture")]
    TableNotFound(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadConsistency {
    SnapshotConsistent,
    BestEffortRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataRow {
    /// Deterministic composite key values ordered according to `spec.key_columns`.
    pub key: Vec<String>,
    /// Column name -> canonical string value (None represents SQL NULL).
    pub columns: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataDiffSpec {
    pub table: String,
    pub key_columns: Vec<String>,
    #[serde(default)]
    pub exclude_columns: Vec<String>,
    #[serde(default)]
    pub where_clause: Option<String>,
    #[serde(default = "default_batch_size")]
    pub batch_size: usize,
    #[serde(default)]
    pub include_values_in_report: bool,
    #[serde(default = "default_max_samples")]
    pub max_diff_samples: usize,
}

fn default_batch_size() -> usize {
    10_000
}

fn default_max_samples() -> usize {
    500
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RowDiffKind {
    SourceOnly,
    TargetOnly,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnValueDiff {
    pub column: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_value: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_value: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowDiffEntry {
    pub key: Vec<String>,
    pub kind: RowDiffKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_columns: Vec<ColumnValueDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataDiffSummary {
    pub source_rows: u64,
    pub target_rows: u64,
    pub identical: u64,
    pub modified: u64,
    pub source_only: u64,
    pub target_only: u64,
    pub samples_truncated: bool,
}

impl DataDiffSummary {
    pub fn total_differences(&self) -> u64 {
        self.modified + self.source_only + self.target_only
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataDiffReport {
    pub table: String,
    pub source: String,
    pub target: String,
    pub key_columns: Vec<String>,
    pub excluded_columns: Vec<String>,
    pub consistency: ReadConsistency,
    pub values_redacted: bool,
    pub summary: DataDiffSummary,
    pub differences: Vec<RowDiffEntry>,
}

/// Streaming, chunked data reader abstraction.
/// Implementations MUST return rows sorted deterministically by `spec.key_columns` ascending.
#[async_trait]
pub trait DataReader: Send + Sync {
    fn consistency(&self) -> ReadConsistency;
    async fn fetch_chunk(
        &self,
        spec: &DataDiffSpec,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<Vec<DataRow>>;
}

/// Computes a deterministic SHA-256 hash of a row's non-excluded columns.
pub fn compute_row_hash(row: &DataRow, excluded: &BTreeSet<String>) -> String {
    let mut hasher = Sha256::new();
    for (col, val) in &row.columns {
        if excluded.contains(col) {
            continue;
        }
        hasher.update(col.as_bytes());
        hasher.update(b"=");
        match val {
            Some(v) => {
                hasher.update(b"1:");
                hasher.update(v.as_bytes());
            }
            None => {
                hasher.update(b"0:NULL");
            }
        }
        hasher.update(b"\x1f");
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Memory-bounded streaming merge-join row comparator.
///
/// Only holds at most one chunk (`spec.batch_size`) from source and one chunk from target
/// in memory at a time, allowing comparison of 1,000,000+ rows with bounded RAM.
pub async fn compare_table_data(
    source_label: impl Into<String>,
    target_label: impl Into<String>,
    source_reader: &dyn DataReader,
    target_reader: &dyn DataReader,
    spec: &DataDiffSpec,
) -> anyhow::Result<DataDiffReport> {
    if spec.key_columns.is_empty() {
        return Err(DataDiffError::MissingUniqueKey(spec.table.clone()).into());
    }
    if spec.batch_size == 0 {
        return Err(DataDiffError::InvalidBatchSize(spec.batch_size).into());
    }

    let excluded: BTreeSet<String> = spec.exclude_columns.iter().cloned().collect();
    let batch = spec.batch_size;

    let mut src_offset = 0usize;
    let mut tgt_offset = 0usize;
    let mut src_buf = source_reader.fetch_chunk(spec, src_offset, batch).await?;
    src_offset += src_buf.len();
    let mut tgt_buf = target_reader.fetch_chunk(spec, tgt_offset, batch).await?;
    tgt_offset += tgt_buf.len();

    let mut si = 0usize;
    let mut ti = 0usize;

    let mut summary = DataDiffSummary {
        source_rows: 0,
        target_rows: 0,
        identical: 0,
        modified: 0,
        source_only: 0,
        target_only: 0,
        samples_truncated: false,
    };
    let mut differences = Vec::new();

    loop {
        if si >= src_buf.len() && !src_buf.is_empty() {
            src_buf = source_reader.fetch_chunk(spec, src_offset, batch).await?;
            src_offset += src_buf.len();
            si = 0;
        }
        if ti >= tgt_buf.len() && !tgt_buf.is_empty() {
            tgt_buf = target_reader.fetch_chunk(spec, tgt_offset, batch).await?;
            tgt_offset += tgt_buf.len();
            ti = 0;
        }

        match (src_buf.get(si), tgt_buf.get(ti)) {
            (None, None) => break,
            (Some(srow), None) => {
                summary.source_rows += 1;
                summary.source_only += 1;
                record_diff(
                    &mut differences,
                    &mut summary.samples_truncated,
                    spec.max_diff_samples,
                    RowDiffEntry {
                        key: srow.key.clone(),
                        kind: RowDiffKind::SourceOnly,
                        source_hash: Some(compute_row_hash(srow, &excluded)),
                        target_hash: None,
                        changed_columns: vec![],
                    },
                );
                si += 1;
            }
            (None, Some(trow)) => {
                summary.target_rows += 1;
                summary.target_only += 1;
                record_diff(
                    &mut differences,
                    &mut summary.samples_truncated,
                    spec.max_diff_samples,
                    RowDiffEntry {
                        key: trow.key.clone(),
                        kind: RowDiffKind::TargetOnly,
                        source_hash: None,
                        target_hash: Some(compute_row_hash(trow, &excluded)),
                        changed_columns: vec![],
                    },
                );
                ti += 1;
            }
            (Some(srow), Some(trow)) => match srow.key.cmp(&trow.key) {
                Ordering::Less => {
                    summary.source_rows += 1;
                    summary.source_only += 1;
                    record_diff(
                        &mut differences,
                        &mut summary.samples_truncated,
                        spec.max_diff_samples,
                        RowDiffEntry {
                            key: srow.key.clone(),
                            kind: RowDiffKind::SourceOnly,
                            source_hash: Some(compute_row_hash(srow, &excluded)),
                            target_hash: None,
                            changed_columns: vec![],
                        },
                    );
                    si += 1;
                }
                Ordering::Greater => {
                    summary.target_rows += 1;
                    summary.target_only += 1;
                    record_diff(
                        &mut differences,
                        &mut summary.samples_truncated,
                        spec.max_diff_samples,
                        RowDiffEntry {
                            key: trow.key.clone(),
                            kind: RowDiffKind::TargetOnly,
                            source_hash: None,
                            target_hash: Some(compute_row_hash(trow, &excluded)),
                            changed_columns: vec![],
                        },
                    );
                    ti += 1;
                }
                Ordering::Equal => {
                    summary.source_rows += 1;
                    summary.target_rows += 1;
                    let sh = compute_row_hash(srow, &excluded);
                    let th = compute_row_hash(trow, &excluded);
                    if sh == th {
                        summary.identical += 1;
                    } else {
                        summary.modified += 1;
                        let changed_columns = diff_row_columns(
                            srow,
                            trow,
                            &excluded,
                            spec.include_values_in_report,
                        );
                        record_diff(
                            &mut differences,
                            &mut summary.samples_truncated,
                            spec.max_diff_samples,
                            RowDiffEntry {
                                key: srow.key.clone(),
                                kind: RowDiffKind::Modified,
                                source_hash: Some(sh),
                                target_hash: Some(th),
                                changed_columns,
                            },
                        );
                    }
                    si += 1;
                    ti += 1;
                }
            },
        }
    }

    let consistency = if source_reader.consistency() == ReadConsistency::SnapshotConsistent
        && target_reader.consistency() == ReadConsistency::SnapshotConsistent
    {
        ReadConsistency::SnapshotConsistent
    } else {
        ReadConsistency::BestEffortRead
    };

    Ok(DataDiffReport {
        table: spec.table.clone(),
        source: source_label.into(),
        target: target_label.into(),
        key_columns: spec.key_columns.clone(),
        excluded_columns: spec.exclude_columns.clone(),
        consistency,
        values_redacted: !spec.include_values_in_report,
        summary,
        differences,
    })
}

fn record_diff(
    out: &mut Vec<RowDiffEntry>,
    truncated: &mut bool,
    max_samples: usize,
    entry: RowDiffEntry,
) {
    if out.len() < max_samples {
        out.push(entry);
    } else {
        *truncated = true;
    }
}

fn diff_row_columns(
    src: &DataRow,
    tgt: &DataRow,
    excluded: &BTreeSet<String>,
    include_values: bool,
) -> Vec<ColumnValueDiff> {
    let mut all_cols: BTreeSet<&str> = BTreeSet::new();
    for k in src.columns.keys().chain(tgt.columns.keys()) {
        if !excluded.contains(k) {
            all_cols.insert(k.as_str());
        }
    }
    let mut diffs = Vec::new();
    for col in all_cols {
        let sv = src.columns.get(col).cloned().flatten();
        let tv = tgt.columns.get(col).cloned().flatten();
        if sv != tv {
            diffs.push(ColumnValueDiff {
                column: col.to_string(),
                source_value: if include_values { Some(sv) } else { None },
                target_value: if include_values { Some(tv) } else { None },
            });
        }
    }
    diffs
}

/// Offline JSON data fixture for deterministic testing and offline `drift data diff`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataFixture {
    pub environment: String,
    pub tables: BTreeMap<String, Vec<BTreeMap<String, Option<String>>>>,
}

impl DataFixture {
    pub fn load(path: &Path) -> Result<Self, DataDiffError> {
        let content = std::fs::read_to_string(path).map_err(|e| DataDiffError::FixtureIo {
            path: path.display().to_string(),
            source: e,
        })?;
        Ok(serde_json::from_str(&content)?)
    }
}

/// In-memory `DataReader` backed by pre-sorted rows or a JSON `DataFixture`.
pub struct InMemoryDataReader {
    rows: Vec<DataRow>,
    consistency: ReadConsistency,
}

impl InMemoryDataReader {
    pub fn from_rows(mut rows: Vec<DataRow>) -> Self {
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        Self {
            rows,
            consistency: ReadConsistency::SnapshotConsistent,
        }
    }

    pub fn from_fixture(
        fixture: &DataFixture,
        table: &str,
        key_columns: &[String],
    ) -> Result<Self, DataDiffError> {
        let raw_rows = fixture
            .tables
            .get(table)
            .ok_or_else(|| DataDiffError::TableNotFound(table.to_string()))?;

        let mut rows = Vec::with_capacity(raw_rows.len());
        for map in raw_rows {
            let key: Vec<String> = key_columns
                .iter()
                .map(|k| map.get(k).cloned().flatten().unwrap_or_default())
                .collect();
            rows.push(DataRow {
                key,
                columns: map.clone(),
            });
        }
        Ok(Self::from_rows(rows))
    }
}

#[async_trait]
impl DataReader for InMemoryDataReader {
    fn consistency(&self) -> ReadConsistency {
        self.consistency
    }

    async fn fetch_chunk(
        &self,
        _spec: &DataDiffSpec,
        offset: usize,
        limit: usize,
    ) -> anyhow::Result<Vec<DataRow>> {
        if offset >= self.rows.len() {
            return Ok(Vec::new());
        }
        let end = (offset + limit).min(self.rows.len());
        Ok(self.rows[offset..end].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_row(part_no: &str, qty: &str, updated_at: &str) -> DataRow {
        let mut cols = BTreeMap::new();
        cols.insert("PART_NO".into(), Some(part_no.into()));
        cols.insert("QTY".into(), Some(qty.into()));
        cols.insert("UPDATED_AT".into(), Some(updated_at.into()));
        DataRow {
            key: vec![part_no.into()],
            columns: cols,
        }
    }

    #[tokio::test]
    async fn compares_rows_with_chunking_exclusions_and_redaction() {
        let src = InMemoryDataReader::from_rows(vec![
            make_row("PART-0001", "120", "2026-01-01"),
            make_row("PART-0002", "48", "2026-01-02"),
            make_row("PART-0003", "24", "2026-01-03"),
        ]);
        let tgt = InMemoryDataReader::from_rows(vec![
            make_row("PART-0001", "100", "2026-01-05"),
            make_row("PART-0002", "48", "2026-01-09"), // only UPDATED_AT differs -> excluded!
            make_row("PART-0004", "36", "2026-01-04"),
        ]);

        let spec = DataDiffSpec {
            table: "dbo.TB_M_PART".into(),
            key_columns: vec!["PART_NO".into()],
            exclude_columns: vec!["UPDATED_AT".into()],
            where_clause: None,
            batch_size: 2, // force multi-chunk streaming
            include_values_in_report: false,
            max_diff_samples: 100,
        };

        let report = compare_table_data("dev", "prod", &src, &tgt, &spec)
            .await
            .unwrap();

        assert_eq!(report.summary.source_rows, 3);
        assert_eq!(report.summary.target_rows, 3);
        assert_eq!(report.summary.identical, 1);
        assert_eq!(report.summary.modified, 1);
        assert_eq!(report.summary.source_only, 1);
        assert_eq!(report.summary.target_only, 1);
        assert!(report.values_redacted);

        // Verify sensitive values are NOT leaked when include_values_in_report = false
        let mod_entry = report
            .differences
            .iter()
            .find(|d| d.kind == RowDiffKind::Modified)
            .unwrap();
        assert_eq!(mod_entry.changed_columns[0].column, "QTY");
        assert!(mod_entry.changed_columns[0].source_value.is_none());
        assert!(mod_entry.changed_columns[0].target_value.is_none());
    }

    #[tokio::test]
    async fn rejects_table_without_unique_key() {
        let src = InMemoryDataReader::from_rows(vec![]);
        let tgt = InMemoryDataReader::from_rows(vec![]);
        let spec = DataDiffSpec {
            table: "dbo.TB_LOGS".into(),
            key_columns: vec![],
            exclude_columns: vec![],
            where_clause: None,
            batch_size: 1000,
            include_values_in_report: false,
            max_diff_samples: 100,
        };
        let err = compare_table_data("dev", "prod", &src, &tgt, &spec)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unsupported without a deterministic unique key"));
    }

    #[tokio::test]
    async fn handles_large_stream_with_bounded_chunks() {
        // Synthetic streaming generator for 50,000 rows processed in 5,000-row chunks
        struct SyntheticStream {
            total: usize,
            mutate_every: usize,
        }
        #[async_trait]
        impl DataReader for SyntheticStream {
            fn consistency(&self) -> ReadConsistency {
                ReadConsistency::SnapshotConsistent
            }
            async fn fetch_chunk(
                &self,
                _spec: &DataDiffSpec,
                offset: usize,
                limit: usize,
            ) -> anyhow::Result<Vec<DataRow>> {
                if offset >= self.total {
                    return Ok(Vec::new());
                }
                let end = (offset + limit).min(self.total);
                let mut rows = Vec::with_capacity(end - offset);
                for i in offset..end {
                    let key = format!("{i:08}");
                    let val = if self.mutate_every > 0 && i % self.mutate_every == 0 {
                        format!("MUTATED_{i}")
                    } else {
                        format!("VAL_{i}")
                    };
                    let mut cols = BTreeMap::new();
                    cols.insert("ID".into(), Some(key.clone()));
                    cols.insert("DATA".into(), Some(val));
                    rows.push(DataRow {
                        key: vec![key],
                        columns: cols,
                    });
                }
                Ok(rows)
            }
        }

        let src = SyntheticStream {
            total: 50_000,
            mutate_every: 0,
        };
        let tgt = SyntheticStream {
            total: 50_000,
            mutate_every: 10_000, // 5 mutated rows: 0, 10000, 20000, 30000, 40000
        };
        let spec = DataDiffSpec {
            table: "dbo.TB_LARGE".into(),
            key_columns: vec!["ID".into()],
            exclude_columns: vec![],
            where_clause: None,
            batch_size: 5_000,
            include_values_in_report: false,
            max_diff_samples: 50,
        };
        let report = compare_table_data("dev", "prod", &src, &tgt, &spec)
            .await
            .unwrap();
        assert_eq!(report.summary.source_rows, 50_000);
        assert_eq!(report.summary.identical, 49_995);
        assert_eq!(report.summary.modified, 5);
    }
}
