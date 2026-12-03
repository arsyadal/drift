use crate::config::SafetyPolicy;
use crate::diff::{DiffReport, DiffStatus};
use crate::model::ObjectKind;
use serde::{Deserialize, Serialize};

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
    pub action: String,
    pub object: String,
    pub kind: ObjectKind,
    pub risk: RiskLevel,
    pub reason: String,
    pub blocked: bool,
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
    pub disclaimer: String,
}

pub fn build_plan(report: &DiffReport, safety: &SafetyPolicy) -> DeploymentPlan {
    let mut operations = Vec::new();

    for obj in &report.objects {
        let qname = obj.qualified_name();
        match obj.status {
            DiffStatus::Identical => continue,
            DiffStatus::Unknown => {
                operations.push(PlannedOperation {
                    action: format!("INSPECT {}", qname),
                    object: qname,
                    kind: obj.kind,
                    risk: RiskLevel::Blocked,
                    reason: obj
                        .reason
                        .clone()
                        .unwrap_or_else(|| "Missing metadata or permissions".to_string()),
                    blocked: true,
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
                };
                operations.push(PlannedOperation {
                    action,
                    object: qname,
                    kind: obj.kind,
                    risk,
                    reason,
                    blocked: false,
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
                };
                operations.push(PlannedOperation {
                    action,
                    object: qname,
                    kind: obj.kind,
                    risk,
                    reason,
                    blocked: false,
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
                operations.push(PlannedOperation {
                    action,
                    object: qname,
                    kind: obj.kind,
                    risk,
                    reason,
                    blocked: destructive_blocked,
                });
            }
        }
    }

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
        disclaimer: "Changes have not been executed. Risk classification is preliminary and does not replace dependency validation.".to_string(),
    }
}
