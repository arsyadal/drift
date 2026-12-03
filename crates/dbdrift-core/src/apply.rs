use crate::config::SafetyPolicy;
use crate::planner::DeploymentPlan;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApplyGuardError {
    #[error("apply blocked: safety.read_only is enabled in drift.toml")]
    ReadOnlyEnabled,
    #[error("apply blocked: target environment '{0}' is marked [PROTECTED] and safety.allow_production_apply is false")]
    ProtectedEnvironment(String),
    #[error("apply blocked: confirmation mismatch — pass `--confirm {expected}` to proceed")]
    ConfirmationMismatch { expected: String },
    #[error("apply blocked: deployment plan contains {0} blocked operation(s)")]
    PlanHasBlockedOperations(usize),
    #[error("apply blocked: destructive SQL detected while safety.allow_destructive is false")]
    DestructiveStatementBlocked,
}

/// Validates all safety invariants before any non-production SQL execution can occur.
pub fn validate_apply_guard(
    plan: &DeploymentPlan,
    statements: &[String],
    safety: &SafetyPolicy,
    confirm_target: Option<&str>,
) -> Result<(), ApplyGuardError> {
    if safety.read_only {
        return Err(ApplyGuardError::ReadOnlyEnabled);
    }

    if plan.target_protected && !safety.allow_production_apply {
        return Err(ApplyGuardError::ProtectedEnvironment(plan.target.clone()));
    }

    if confirm_target != Some(plan.target.as_str()) {
        return Err(ApplyGuardError::ConfirmationMismatch {
            expected: plan.target.clone(),
        });
    }

    if plan.blocked_count > 0 {
        return Err(ApplyGuardError::PlanHasBlockedOperations(plan.blocked_count));
    }

    if !safety.allow_destructive {
        for stmt in statements {
            let upper = stmt.trim_start().to_ascii_uppercase();
            if upper.starts_with("DROP ")
                || upper.starts_with("TRUNCATE ")
                || upper.contains(" DROP COLUMN ")
            {
                return Err(ApplyGuardError::DestructiveStatementBlocked);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plan(protected: bool, blocked_count: usize) -> DeploymentPlan {
        DeploymentPlan {
            source: "dev".into(),
            target: "qas".into(),
            target_protected: protected,
            preview_only: true,
            operations: vec![],
            planned_count: 1,
            blocked_count,
            cycle_warnings: vec![],
            disclaimer: String::new(),
        }
    }

    #[test]
    fn refuses_apply_when_read_only_is_default() {
        let plan = sample_plan(false, 0);
        let err = validate_apply_guard(&plan, &[], &SafetyPolicy::default(), Some("qas")).unwrap_err();
        assert_eq!(err, ApplyGuardError::ReadOnlyEnabled);
    }

    #[test]
    fn refuses_apply_on_protected_environment() {
        let plan = sample_plan(true, 0);
        let safety = SafetyPolicy {
            read_only: false,
            allow_production_apply: false,
            ..SafetyPolicy::default()
        };
        let err = validate_apply_guard(&plan, &[], &safety, Some("qas")).unwrap_err();
        assert_eq!(err, ApplyGuardError::ProtectedEnvironment("qas".into()));
    }

    #[test]
    fn refuses_destructive_sql_unless_explicitly_allowed() {
        let plan = sample_plan(false, 0);
        let safety = SafetyPolicy {
            read_only: false,
            allow_destructive: false,
            ..SafetyPolicy::default()
        };
        let err = validate_apply_guard(
            &plan,
            &["DROP TABLE dbo.OLD_TABLE".into()],
            &safety,
            Some("qas"),
        )
        .unwrap_err();
        assert_eq!(err, ApplyGuardError::DestructiveStatementBlocked);
    }

    #[test]
    fn allows_controlled_non_production_apply_when_all_guards_satisfied() {
        let plan = sample_plan(false, 0);
        let safety = SafetyPolicy {
            read_only: false,
            allow_destructive: false,
            allow_production_apply: false,
            ..SafetyPolicy::default()
        };
        assert!(validate_apply_guard(
            &plan,
            &["CREATE INDEX IX_TEST ON dbo.TB_ORDER (STATUS);".into()],
            &safety,
            Some("qas"),
        )
        .is_ok());
    }
}
