use crate::config::SafetyPolicy;
use crate::diff::{DiffReport, DiffStatus};
use crate::model::{DatabaseSchema, ObjectKind};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RiskLevel {
    Low,
    Review,
    High,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedOperation {
    pub order: usize,
    pub action: String,
    pub object: String,
    pub kind: ObjectKind,
    pub status: DiffStatus,
    pub risk: RiskLevel,
    pub reason: String,
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentPlan {
    pub source: String,
    pub target: String,
    pub target_protected: bool,
    pub preview_only: bool,
    pub operations: Vec<PlannedOperation>,
    pub planned_count: usize,
    pub blocked_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cycle_warnings: Vec<String>,
    pub disclaimer: String,
}

/// Builds a deployment plan without explicit table dependency metadata (backward-compatible helper).
pub fn build_plan(report: &DiffReport, safety: &SafetyPolicy) -> DeploymentPlan {
    build_plan_with_dependencies(report, None, safety)
}

/// Builds a topologically ordered deployment plan using foreign-key, index, and trigger
/// dependency relationships from the source schema.
pub fn build_plan_with_dependencies(
    report: &DiffReport,
    source_schema: Option<&DatabaseSchema>,
    safety: &SafetyPolicy,
) -> DeploymentPlan {
    let mut raw_ops: Vec<PlannedOperation> = Vec::new();
    let dep_map = source_schema
        .map(extract_dependency_edges)
        .unwrap_or_default();

    for obj in &report.objects {
        let qname = obj.qualified_name();
        let deps = dep_map.get(&qname).cloned().unwrap_or_default();

        match obj.status {
            DiffStatus::Identical => continue,
            DiffStatus::Unknown => {
                raw_ops.push(PlannedOperation {
                    order: 0,
                    action: format!("INSPECT {}", qname),
                    object: qname,
                    kind: obj.kind,
                    status: obj.status,
                    risk: RiskLevel::Blocked,
                    reason: obj
                        .reason
                        .clone()
                        .unwrap_or_else(|| "Missing metadata or permissions".to_string()),
                    blocked: true,
                    depends_on: deps,
                });
            }
            DiffStatus::Added => {
                let (action, risk, reason) = match obj.kind {
                    ObjectKind::Index => (
                        format!("CREATE INDEX {}", qname),
                        RiskLevel::Low,
                        "Non-destructive index creation (verify table locking impact)".to_string(),
                    ),
                    ObjectKind::Table => (
                        format!("CREATE TABLE {}", qname),
                        RiskLevel::Low,
                        "New table creation".to_string(),
                    ),
                    ObjectKind::Procedure => (
                        format!("CREATE PROCEDURE {}", qname),
                        RiskLevel::Review,
                        "New programmable object; review permissions and dependencies".to_string(),
                    ),
                    ObjectKind::View => (
                        format!("CREATE VIEW {}", qname),
                        RiskLevel::Review,
                        "New view; verify referenced objects".to_string(),
                    ),
                    ObjectKind::Function => (
                        format!("CREATE FUNCTION {}", qname),
                        RiskLevel::Review,
                        "New function; review performance impact".to_string(),
                    ),
                    ObjectKind::Trigger => (
                        format!("CREATE TRIGGER {}", qname),
                        RiskLevel::High,
                        "Triggers alter DML runtime behavior; manual review required".to_string(),
                    ),
                    ObjectKind::Sequence => (
                        format!("CREATE SEQUENCE {}", qname),
                        RiskLevel::Low,
                        "New sequence object".to_string(),
                    ),
                    ObjectKind::AgentJob => (
                        format!("CREATE AGENT JOB {}", qname),
                        RiskLevel::Review,
                        "SQL Agent job creation requires msdb review and schedule validation"
                            .to_string(),
                    ),
                };
                raw_ops.push(PlannedOperation {
                    order: 0,
                    action,
                    object: qname,
                    kind: obj.kind,
                    status: obj.status,
                    risk,
                    reason,
                    blocked: false,
                    depends_on: deps,
                });
            }
            DiffStatus::Modified => {
                let (action, risk, reason) = match obj.kind {
                    ObjectKind::Table => (
                        format!("ALTER TABLE {}", qname),
                        RiskLevel::High,
                        "Schema alteration may cause data loss or table locking".to_string(),
                    ),
                    ObjectKind::Procedure => (
                        format!("ALTER PROCEDURE {}", qname),
                        RiskLevel::Review,
                        "Behavioral change in stored procedure; manual SQL review required"
                            .to_string(),
                    ),
                    ObjectKind::View => (
                        format!("ALTER VIEW {}", qname),
                        RiskLevel::Review,
                        "View definition changed".to_string(),
                    ),
                    ObjectKind::Function => (
                        format!("ALTER FUNCTION {}", qname),
                        RiskLevel::Review,
                        "Function definition changed".to_string(),
                    ),
                    ObjectKind::Trigger => (
                        format!("ALTER TRIGGER {}", qname),
                        RiskLevel::High,
                        "Trigger behavior or enabled state changed".to_string(),
                    ),
                    ObjectKind::Index => (
                        format!("REBUILD/ALTER INDEX {}", qname),
                        RiskLevel::Review,
                        "Index definition changed; may lock table during rebuild".to_string(),
                    ),
                    ObjectKind::Sequence => (
                        format!("ALTER SEQUENCE {}", qname),
                        RiskLevel::Review,
                        "Sequence configuration changed".to_string(),
                    ),
                    ObjectKind::AgentJob => (
                        format!("ALTER AGENT JOB {}", qname),
                        RiskLevel::Review,
                        "SQL Agent job steps or schedules changed".to_string(),
                    ),
                };
                raw_ops.push(PlannedOperation {
                    order: 0,
                    action,
                    object: qname,
                    kind: obj.kind,
                    status: obj.status,
                    risk,
                    reason,
                    blocked: false,
                    depends_on: deps,
                });
            }
            DiffStatus::Removed => {
                let destructive_blocked = !safety.allow_destructive
                    || (report.target_protected && !safety.allow_production_apply);
                let action = format!("DROP {} {}", obj.kind.as_str().to_uppercase(), qname);
                let risk = if destructive_blocked {
                    RiskLevel::Blocked
                } else {
                    RiskLevel::High
                };
                let reason = if destructive_blocked {
                    "Destructive DROP operation blocked by safety policy".to_string()
                } else {
                    "Destructive DROP operation; backup required before execution".to_string()
                };
                raw_ops.push(PlannedOperation {
                    order: 0,
                    action,
                    object: qname,
                    kind: obj.kind,
                    status: obj.status,
                    risk,
                    reason,
                    blocked: destructive_blocked,
                    depends_on: deps,
                });
            }
        }
    }

    let (operations, cycle_warnings) = topological_sort_operations(raw_ops);
    let blocked_count = operations.iter().filter(|op| op.blocked).count();
    let planned_count = operations.len();

    DeploymentPlan {
        source: report.source.clone(),
        target: report.target.clone(),
        target_protected: report.target_protected,
        preview_only: true,
        operations,
        planned_count,
        blocked_count,
        cycle_warnings,
        disclaimer: "Changes have not been executed. Risk classification is preliminary and should be reviewed by a DBA before production deployment.".to_string(),
    }
}

fn kind_priority(kind: ObjectKind, status: DiffStatus) -> u8 {
    // Drops execute last (in reverse dependency order)
    if status == DiffStatus::Removed {
        return match kind {
            ObjectKind::AgentJob => 20,
            ObjectKind::Trigger => 21,
            ObjectKind::Procedure => 22,
            ObjectKind::Function => 23,
            ObjectKind::View => 24,
            ObjectKind::Index => 25,
            ObjectKind::Table => 26,
            ObjectKind::Sequence => 27,
        };
    }
    match kind {
        ObjectKind::Sequence => 1,
        ObjectKind::Table => 2,
        ObjectKind::Index => 3,
        ObjectKind::View => 4,
        ObjectKind::Function => 5,
        ObjectKind::Procedure => 6,
        ObjectKind::Trigger => 7,
        ObjectKind::AgentJob => 8,
    }
}

/// Extracts dependency edges `object -> [dependencies that must exist first]`.
fn extract_dependency_edges(schema: &DatabaseSchema) -> BTreeMap<String, Vec<String>> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for table in &schema.tables {
        let qname = table.qualified_name();
        for fk in &table.foreign_keys {
            let parent = format!("{}.{}", fk.referenced_schema, fk.referenced_table);
            if parent != qname {
                edges.entry(qname.clone()).or_default().insert(parent);
            }
        }
    }

    for idx in &schema.indexes {
        let idx_qname = format!("{}.{}", idx.schema, idx.name);
        let tbl_qname = format!("{}.{}", idx.schema, idx.table_name);
        edges.entry(idx_qname).or_default().insert(tbl_qname);
    }

    for trig in &schema.triggers {
        let trig_qname = format!("{}.{}", trig.schema, trig.name);
        let tbl_qname = format!("{}.{}", trig.schema, trig.table_name);
        edges.entry(trig_qname).or_default().insert(tbl_qname);
    }

    edges
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

/// Deterministic Kahn's topological sort with priority tie-breaking by object kind & name.
fn topological_sort_operations(
    mut ops: Vec<PlannedOperation>,
) -> (Vec<PlannedOperation>, Vec<String>) {
    ops.sort_by(|a, b| {
        (kind_priority(a.kind, a.status), &a.object)
            .cmp(&(kind_priority(b.kind, b.status), &b.object))
    });

    let n = ops.len();
    let name_to_idx: BTreeMap<String, usize> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| (op.object.clone(), i))
        .collect();

    let mut in_degree = vec![0usize; n];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (i, op) in ops.iter().enumerate() {
        for dep in &op.depends_on {
            if let Some(&dep_idx) = name_to_idx.get(dep) {
                if dep_idx != i && op.status != DiffStatus::Removed {
                    adj[dep_idx].push(i);
                    in_degree[i] += 1;
                }
            }
        }
    }

    let mut ready: BinaryHeap<Reverse<usize>> = (0..n)
        .filter(|&i| in_degree[i] == 0)
        .map(Reverse)
        .collect();
    let mut ordered_indices = Vec::with_capacity(n);

    while let Some(Reverse(u)) = ready.pop() {
        ordered_indices.push(u);
        for &v in &adj[u] {
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                ready.push(Reverse(v));
            }
        }
    }

    let mut warnings = Vec::new();
    if ordered_indices.len() < n {
        warnings.push(
            "Circular dependency detected among planned operations; manual ordering review required."
                .to_string(),
        );
        for i in 0..n {
            if !ordered_indices.contains(&i) {
                ordered_indices.push(i);
            }
        }
    }

    let mut slots: Vec<Option<PlannedOperation>> = ops.into_iter().map(Some).collect();
    let mut result = Vec::with_capacity(n);
    for (step, idx) in ordered_indices.into_iter().enumerate() {
        if let Some(mut op) = slots[idx].take() {
            op.order = step + 1;
            result.push(op);
        }
    }
    (result, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DiffPolicy;
    use crate::diff::compare_schemas;
    use crate::model::{ColumnDef, DatabaseEngine, ForeignKeyDef, TableDef};

    #[test]
    fn topological_sort_places_parent_table_before_child_table() {
        let mut src = DatabaseSchema::empty(DatabaseEngine::Mssql, "dev");
        let tgt = DatabaseSchema::empty(DatabaseEngine::Mssql, "prod");

        // Child table alphabetically BEFORE parent table (`AA_CHILD` < `ZZ_PARENT`)
        src.tables.push(TableDef {
            schema: "dbo".into(),
            name: "AA_CHILD".into(),
            columns: vec![ColumnDef {
                name: "PARENT_ID".into(),
                ordinal: 1,
                data_type: "bigint".into(),
                max_length: Some(8),
                precision: Some(19),
                scale: Some(0),
                nullable: false,
                default_value: None,
                is_identity: false,
            }],
            primary_key: None,
            foreign_keys: vec![ForeignKeyDef {
                name: "FK_CHILD_PARENT".into(),
                columns: vec!["PARENT_ID".into()],
                referenced_schema: "dbo".into(),
                referenced_table: "ZZ_PARENT".into(),
                referenced_columns: vec!["ID".into()],
                on_delete: "NO_ACTION".into(),
                on_update: "NO_ACTION".into(),
            }],
            constraints: vec![],
        });
        src.tables.push(TableDef {
            schema: "dbo".into(),
            name: "ZZ_PARENT".into(),
            columns: vec![ColumnDef {
                name: "ID".into(),
                ordinal: 1,
                data_type: "bigint".into(),
                max_length: Some(8),
                precision: Some(19),
                scale: Some(0),
                nullable: false,
                default_value: None,
                is_identity: true,
            }],
            primary_key: None,
            foreign_keys: vec![],
            constraints: vec![],
        });

        let report = compare_schemas(
            "dev",
            "prod",
            false,
            &src,
            &tgt,
            &DiffPolicy::default(),
            &BTreeMap::new(),
            None,
        );
        let plan = build_plan_with_dependencies(&report, Some(&src), &SafetyPolicy::default());
        assert_eq!(plan.operations[0].object, "dbo.ZZ_PARENT");
        assert_eq!(plan.operations[1].object, "dbo.AA_CHILD");
        assert!(plan.cycle_warnings.is_empty());
    }
}
