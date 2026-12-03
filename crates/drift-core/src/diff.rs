use crate::config::DiffPolicy;
use crate::model::{
    DatabaseSchema, IndexDef, ObjectKind, ProgrammableObject, SequenceDef, TableDef, TriggerDef,
};
use crate::normalizer::normalize_sql;
use crate::DRIFT_VERSION;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DiffStatus {
    Added,
    Removed,
    Modified,
    Identical,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectDiff {
    pub kind: ObjectKind,
    pub schema: String,
    pub name: String,
    pub status: DiffStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ObjectDiff {
    pub fn qualified_name(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub identical: usize,
    pub unknown: usize,
    pub total: usize,
}

impl DiffSummary {
    pub fn difference_count(&self) -> usize {
        self.added + self.removed + self.modified + self.unknown
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffReport {
    pub drift_version: String,
    pub source: String,
    pub target: String,
    pub target_protected: bool,
    pub read_only: bool,
    pub summary: DiffSummary,
    pub objects: Vec<ObjectDiff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl DiffReport {
    pub fn has_differences(&self) -> bool {
        self.summary.difference_count() > 0
    }
}

pub fn compare_schemas(
    source_label: impl Into<String>,
    target_label: impl Into<String>,
    target_protected: bool,
    source: &DatabaseSchema,
    target: &DatabaseSchema,
    policy: &DiffPolicy,
    mappings: &BTreeMap<String, String>,
    only_kinds: Option<&[ObjectKind]>,
) -> DiffReport {
    let mut objects = Vec::new();
    let include = |kind: ObjectKind| match only_kinds {
        Some(list) if !list.is_empty() => list.contains(&kind),
        _ => true,
    };

    if include(ObjectKind::Table) {
        diff_tables(&source.tables, &target.tables, &mut objects);
    }
    if include(ObjectKind::Index) {
        diff_indexes(&source.indexes, &target.indexes, &mut objects);
    }
    if include(ObjectKind::Procedure) {
        diff_programmables(
            ObjectKind::Procedure,
            &source.procedures,
            &target.procedures,
            policy,
            mappings,
            &mut objects,
        );
    }
    if include(ObjectKind::View) {
        diff_programmables(
            ObjectKind::View,
            &source.views,
            &target.views,
            policy,
            mappings,
            &mut objects,
        );
    }
    if include(ObjectKind::Function) {
        diff_programmables(
            ObjectKind::Function,
            &source.functions,
            &target.functions,
            policy,
            mappings,
            &mut objects,
        );
    }
    if include(ObjectKind::Trigger) {
        diff_triggers(&source.triggers, &target.triggers, policy, mappings, &mut objects);
    }
    if include(ObjectKind::Sequence) {
        diff_sequences(&source.sequences, &target.sequences, &mut objects);
    }

    // Deterministic ordering
    objects.sort_by(|a, b| {
        (a.status, a.kind, &a.schema, &a.name).cmp(&(b.status, b.kind, &b.schema, &b.name))
    });

    let mut summary = DiffSummary::default();
    for obj in &objects {
        match obj.status {
            DiffStatus::Added => summary.added += 1,
            DiffStatus::Removed => summary.removed += 1,
            DiffStatus::Modified => summary.modified += 1,
            DiffStatus::Identical => summary.identical += 1,
            DiffStatus::Unknown => summary.unknown += 1,
        }
    }
    summary.total = objects.len();

    let mut warnings = Vec::new();
    warnings.extend(source.warnings.iter().map(|w| format!("[source] {w}")));
    warnings.extend(target.warnings.iter().map(|w| format!("[target] {w}")));

    DiffReport {
        drift_version: DRIFT_VERSION.to_string(),
        source: source_label.into(),
        target: target_label.into(),
        target_protected,
        read_only: true,
        summary,
        objects,
        warnings,
    }
}

fn diff_tables(source: &[TableDef], target: &[TableDef], out: &mut Vec<ObjectDiff>) {
    let src_map: BTreeMap<(&str, &str), &TableDef> = source
        .iter()
        .map(|t| ((t.schema.as_str(), t.name.as_str()), t))
        .collect();
    let tgt_map: BTreeMap<(&str, &str), &TableDef> = target
        .iter()
        .map(|t| ((t.schema.as_str(), t.name.as_str()), t))
        .collect();

    let keys: BTreeSet<(&str, &str)> = src_map.keys().chain(tgt_map.keys()).copied().collect();

    for key in keys {
        let (schema, name) = key;
        match (src_map.get(&key), tgt_map.get(&key)) {
            (Some(_), None) => out.push(ObjectDiff {
                kind: ObjectKind::Table,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Added,
                details: vec!["Table exists in source only".to_string()],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (None, Some(_)) => out.push(ObjectDiff {
                kind: ObjectKind::Table,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Removed,
                details: vec!["Table exists in target only".to_string()],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (Some(src), Some(tgt)) => {
                let details = compare_table_details(src, tgt);
                let status = if details.is_empty() {
                    DiffStatus::Identical
                } else {
                    DiffStatus::Modified
                };
                out.push(ObjectDiff {
                    kind: ObjectKind::Table,
                    schema: schema.to_string(),
                    name: name.to_string(),
                    status,
                    details,
                    source_sql: None,
                    target_sql: None,
                    reason: None,
                });
            }
            (None, None) => {}
        }
    }
}

fn compare_table_details(src: &TableDef, tgt: &TableDef) -> Vec<String> {
    let mut details = Vec::new();

    let src_cols: BTreeMap<&str, _> = src.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let tgt_cols: BTreeMap<&str, _> = tgt.columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let col_names: BTreeSet<&str> = src_cols.keys().chain(tgt_cols.keys()).copied().collect();

    for col in col_names {
        match (src_cols.get(col), tgt_cols.get(col)) {
            (Some(_), None) => details.push(format!("Column added: {col}")),
            (None, Some(_)) => details.push(format!("Column removed: {col}")),
            (Some(sc), Some(tc)) => {
                if sc.data_type != tc.data_type
                    || sc.max_length != tc.max_length
                    || sc.precision != tc.precision
                    || sc.scale != tc.scale
                {
                    details.push(format!(
                        "Column type changed: {col} ({:?} -> {:?})",
                        tc.data_type, sc.data_type
                    ));
                }
                if sc.nullable != tc.nullable {
                    details.push(format!(
                        "Column nullability changed: {col} (target nullable={}, source nullable={})",
                        tc.nullable, sc.nullable
                    ));
                }
                if sc.default_value != tc.default_value {
                    details.push(format!("Column default changed: {col}"));
                }
                if sc.is_identity != tc.is_identity {
                    details.push(format!("Column identity changed: {col}"));
                }
            }
            (None, None) => {}
        }
    }

    if src.primary_key != tgt.primary_key {
        details.push("Primary key definition differs".to_string());
    }
    if src.foreign_keys != tgt.foreign_keys {
        details.push("Foreign key definitions differ".to_string());
    }
    if src.constraints != tgt.constraints {
        details.push("Table constraints differ".to_string());
    }

    details
}

fn diff_indexes(source: &[IndexDef], target: &[IndexDef], out: &mut Vec<ObjectDiff>) {
    let src_map: BTreeMap<(&str, &str), &IndexDef> = source
        .iter()
        .map(|idx| ((idx.schema.as_str(), idx.name.as_str()), idx))
        .collect();
    let tgt_map: BTreeMap<(&str, &str), &IndexDef> = target
        .iter()
        .map(|idx| ((idx.schema.as_str(), idx.name.as_str()), idx))
        .collect();
    let keys: BTreeSet<(&str, &str)> = src_map.keys().chain(tgt_map.keys()).copied().collect();

    for key in keys {
        let (schema, name) = key;
        match (src_map.get(&key), tgt_map.get(&key)) {
            (Some(src), None) => out.push(ObjectDiff {
                kind: ObjectKind::Index,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Added,
                details: vec![format!("Index on {}.{}", src.schema, src.table_name)],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (None, Some(tgt)) => out.push(ObjectDiff {
                kind: ObjectKind::Index,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Removed,
                details: vec![format!("Index on {}.{}", tgt.schema, tgt.table_name)],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (Some(src), Some(tgt)) => {
                let mut details = Vec::new();
                if src.table_name != tgt.table_name {
                    details.push(format!(
                        "Table changed: {} -> {}",
                        tgt.table_name, src.table_name
                    ));
                }
                if src.is_unique != tgt.is_unique {
                    details.push("Uniqueness differs".to_string());
                }
                if src.is_clustered != tgt.is_clustered {
                    details.push("Clustered attribute differs".to_string());
                }
                if src.key_columns != tgt.key_columns {
                    details.push("Key columns or sort order differ".to_string());
                }
                if src.included_columns != tgt.included_columns {
                    details.push("Included columns differ".to_string());
                }
                if src.filter_definition != tgt.filter_definition {
                    details.push("Filter definition differs".to_string());
                }
                let status = if details.is_empty() {
                    DiffStatus::Identical
                } else {
                    DiffStatus::Modified
                };
                out.push(ObjectDiff {
                    kind: ObjectKind::Index,
                    schema: schema.to_string(),
                    name: name.to_string(),
                    status,
                    details,
                    source_sql: None,
                    target_sql: None,
                    reason: None,
                });
            }
            (None, None) => {}
        }
    }
}

fn diff_programmables(
    kind: ObjectKind,
    source: &[ProgrammableObject],
    target: &[ProgrammableObject],
    policy: &DiffPolicy,
    mappings: &BTreeMap<String, String>,
    out: &mut Vec<ObjectDiff>,
) {
    let src_map: BTreeMap<(&str, &str), &ProgrammableObject> = source
        .iter()
        .map(|o| ((o.schema.as_str(), o.name.as_str()), o))
        .collect();
    let tgt_map: BTreeMap<(&str, &str), &ProgrammableObject> = target
        .iter()
        .map(|o| ((o.schema.as_str(), o.name.as_str()), o))
        .collect();
    let keys: BTreeSet<(&str, &str)> = src_map.keys().chain(tgt_map.keys()).copied().collect();

    for key in keys {
        let (schema, name) = key;
        match (src_map.get(&key), tgt_map.get(&key)) {
            (Some(src), None) => {
                if !src.definition_accessible {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Unknown,
                        details: vec![],
                        source_sql: None,
                        target_sql: None,
                        reason: Some("Source definition inaccessible (missing VIEW DEFINITION permission or encrypted object)".to_string()),
                    });
                } else {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Added,
                        details: vec![format!("{} exists in source only", kind.as_str())],
                        source_sql: src.definition.clone(),
                        target_sql: None,
                        reason: None,
                    });
                }
            }
            (None, Some(tgt)) => {
                if !tgt.definition_accessible {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Unknown,
                        details: vec![],
                        source_sql: None,
                        target_sql: None,
                        reason: Some("Target definition inaccessible (missing VIEW DEFINITION permission or encrypted object)".to_string()),
                    });
                } else {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Removed,
                        details: vec![format!("{} exists in target only", kind.as_str())],
                        source_sql: None,
                        target_sql: tgt.definition.clone(),
                        reason: None,
                    });
                }
            }
            (Some(src), Some(tgt)) => {
                if !src.definition_accessible || !tgt.definition_accessible {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Unknown,
                        details: vec![],
                        source_sql: None,
                        target_sql: None,
                        reason: Some(
                            "Insufficient permissions or encrypted definition; cannot verify equality"
                                .to_string(),
                        ),
                    });
                    continue;
                }
                let src_raw = src.definition.as_deref().unwrap_or("");
                let tgt_raw = tgt.definition.as_deref().unwrap_or("");
                let src_norm = normalize_sql(src_raw, policy, mappings);
                let tgt_norm = normalize_sql(tgt_raw, policy, &BTreeMap::new());

                if src_norm == tgt_norm && src.options == tgt.options {
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Identical,
                        details: vec![],
                        source_sql: None,
                        target_sql: None,
                        reason: None,
                    });
                } else {
                    let mut details = Vec::new();
                    if src_norm != tgt_norm {
                        details.push("SQL definition differs".to_string());
                    }
                    if src.options != tgt.options {
                        details.push("Object options differ".to_string());
                    }
                    out.push(ObjectDiff {
                        kind,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Modified,
                        details,
                        source_sql: src.definition.clone(),
                        target_sql: tgt.definition.clone(),
                        reason: None,
                    });
                }
            }
            (None, None) => {}
        }
    }
}

fn diff_triggers(
    source: &[TriggerDef],
    target: &[TriggerDef],
    policy: &DiffPolicy,
    mappings: &BTreeMap<String, String>,
    out: &mut Vec<ObjectDiff>,
) {
    let src_map: BTreeMap<(&str, &str), &TriggerDef> = source
        .iter()
        .map(|t| ((t.schema.as_str(), t.name.as_str()), t))
        .collect();
    let tgt_map: BTreeMap<(&str, &str), &TriggerDef> = target
        .iter()
        .map(|t| ((t.schema.as_str(), t.name.as_str()), t))
        .collect();
    let keys: BTreeSet<(&str, &str)> = src_map.keys().chain(tgt_map.keys()).copied().collect();

    for key in keys {
        let (schema, name) = key;
        match (src_map.get(&key), tgt_map.get(&key)) {
            (Some(src), None) => out.push(ObjectDiff {
                kind: ObjectKind::Trigger,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Added,
                details: vec![format!("Trigger on {}.{}", src.schema, src.table_name)],
                source_sql: src.definition.clone(),
                target_sql: None,
                reason: None,
            }),
            (None, Some(tgt)) => out.push(ObjectDiff {
                kind: ObjectKind::Trigger,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Removed,
                details: vec![format!("Trigger on {}.{}", tgt.schema, tgt.table_name)],
                source_sql: None,
                target_sql: tgt.definition.clone(),
                reason: None,
            }),
            (Some(src), Some(tgt)) => {
                if !src.definition_accessible || !tgt.definition_accessible {
                    out.push(ObjectDiff {
                        kind: ObjectKind::Trigger,
                        schema: schema.to_string(),
                        name: name.to_string(),
                        status: DiffStatus::Unknown,
                        details: vec![],
                        source_sql: None,
                        target_sql: None,
                        reason: Some("Trigger definition inaccessible".to_string()),
                    });
                    continue;
                }
                let mut details = Vec::new();
                if src.is_disabled != tgt.is_disabled {
                    details.push(format!(
                        "Enabled state differs (target disabled={}, source disabled={})",
                        tgt.is_disabled, src.is_disabled
                    ));
                }
                if src.is_instead_of != tgt.is_instead_of {
                    details.push("Trigger type (AFTER vs INSTEAD OF) differs".to_string());
                }
                let src_norm = normalize_sql(src.definition.as_deref().unwrap_or(""), policy, mappings);
                let tgt_norm = normalize_sql(
                    tgt.definition.as_deref().unwrap_or(""),
                    policy,
                    &BTreeMap::new(),
                );
                if src_norm != tgt_norm {
                    details.push("Trigger SQL definition differs".to_string());
                }
                let status = if details.is_empty() {
                    DiffStatus::Identical
                } else {
                    DiffStatus::Modified
                };
                out.push(ObjectDiff {
                    kind: ObjectKind::Trigger,
                    schema: schema.to_string(),
                    name: name.to_string(),
                    status,
                    details,
                    source_sql: if status == DiffStatus::Modified {
                        src.definition.clone()
                    } else {
                        None
                    },
                    target_sql: if status == DiffStatus::Modified {
                        tgt.definition.clone()
                    } else {
                        None
                    },
                    reason: None,
                });
            }
            (None, None) => {}
        }
    }
}

fn diff_sequences(source: &[SequenceDef], target: &[SequenceDef], out: &mut Vec<ObjectDiff>) {
    let src_map: BTreeMap<(&str, &str), &SequenceDef> = source
        .iter()
        .map(|s| ((s.schema.as_str(), s.name.as_str()), s))
        .collect();
    let tgt_map: BTreeMap<(&str, &str), &SequenceDef> = target
        .iter()
        .map(|s| ((s.schema.as_str(), s.name.as_str()), s))
        .collect();
    let keys: BTreeSet<(&str, &str)> = src_map.keys().chain(tgt_map.keys()).copied().collect();

    for key in keys {
        let (schema, name) = key;
        match (src_map.get(&key), tgt_map.get(&key)) {
            (Some(_), None) => out.push(ObjectDiff {
                kind: ObjectKind::Sequence,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Added,
                details: vec!["Sequence exists in source only".to_string()],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (None, Some(_)) => out.push(ObjectDiff {
                kind: ObjectKind::Sequence,
                schema: schema.to_string(),
                name: name.to_string(),
                status: DiffStatus::Removed,
                details: vec!["Sequence exists in target only".to_string()],
                source_sql: None,
                target_sql: None,
                reason: None,
            }),
            (Some(src), Some(tgt)) => {
                let status = if src == tgt {
                    DiffStatus::Identical
                } else {
                    DiffStatus::Modified
                };
                out.push(ObjectDiff {
                    kind: ObjectKind::Sequence,
                    schema: schema.to_string(),
                    name: name.to_string(),
                    status,
                    details: if status == DiffStatus::Modified {
                        vec!["Sequence configuration differs".to_string()]
                    } else {
                        vec![]
                    },
                    source_sql: None,
                    target_sql: None,
                    reason: None,
                });
            }
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DatabaseEngine;

    #[test]
    fn inaccessible_objects_are_marked_unknown_never_identical() {
        let mut src = DatabaseSchema::empty(DatabaseEngine::Mssql, "dev");
        let mut tgt = DatabaseSchema::empty(DatabaseEngine::Mssql, "prod");

        src.procedures.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "SP_SECRET".into(),
            definition: None,
            definition_accessible: false,
            options: BTreeMap::new(),
        });
        tgt.procedures.push(ProgrammableObject {
            schema: "dbo".into(),
            name: "SP_SECRET".into(),
            definition: None,
            definition_accessible: false,
            options: BTreeMap::new(),
        });

        let report = compare_schemas(
            "dev",
            "prod",
            true,
            &src,
            &tgt,
            &DiffPolicy::default(),
            &BTreeMap::new(),
            None,
        );

        assert_eq!(report.summary.unknown, 1);
        assert_eq!(report.summary.identical, 0);
        assert_eq!(report.objects[0].status, DiffStatus::Unknown);
    }
}
