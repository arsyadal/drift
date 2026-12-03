use drift_core::config::{DiffPolicy, DriftConfig, SafetyPolicy};
use drift_core::diff::{compare_schemas, DiffStatus};
use drift_core::model::{DatabaseEngine, DatabaseSchema, ObjectKind};
use drift_core::planner::{build_plan, RiskLevel};
use drift_core::snapshot::SchemaSnapshot;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[test]
fn offline_fixture_diff_is_deterministic_and_accurate() {
    let dev = SchemaSnapshot::load(&fixture_path("dev_snapshot.json")).unwrap();
    let prod = SchemaSnapshot::load(&fixture_path("prod_snapshot.json")).unwrap();

    let report1 = compare_schemas(
        "dev",
        "prod",
        true,
        &dev.schema,
        &prod.schema,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        None,
    );
    let report2 = compare_schemas(
        "dev",
        "prod",
        true,
        &dev.schema,
        &prod.schema,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        None,
    );

    assert_eq!(report1, report2);
    assert_eq!(report1.summary.added, 1); // IX_ORDER_STATUS
    assert_eq!(report1.summary.removed, 1); // TB_ORDER_BACKUP
    assert_eq!(report1.summary.modified, 3); // TB_ORDER, SP_REGISTER_ORDER, SP_PROCESS_ORDER
    assert_eq!(report1.summary.identical, 2); // TB_PART, VW_ORDER_SUMMARY
    assert_eq!(report1.summary.unknown, 0);
    assert!(report1.has_differences());
}

#[test]
fn procedure_filter_only_compares_procedures() {
    let dev = SchemaSnapshot::load(&fixture_path("dev_snapshot.json")).unwrap();
    let prod = SchemaSnapshot::load(&fixture_path("prod_snapshot.json")).unwrap();

    let report = compare_schemas(
        "dev",
        "prod",
        true,
        &dev.schema,
        &prod.schema,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        Some(&[ObjectKind::Procedure]),
    );

    assert_eq!(report.summary.total, 2);
    assert_eq!(report.summary.modified, 2);
    assert!(report
        .objects
        .iter()
        .all(|o| o.kind == ObjectKind::Procedure && o.status == DiffStatus::Modified));
}

#[test]
fn deployment_plan_blocks_destructive_drops_by_default() {
    let dev = SchemaSnapshot::load(&fixture_path("dev_snapshot.json")).unwrap();
    let prod = SchemaSnapshot::load(&fixture_path("prod_snapshot.json")).unwrap();

    let report = compare_schemas(
        "dev",
        "prod",
        true,
        &dev.schema,
        &prod.schema,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        None,
    );
    let plan = build_plan(&report, &SafetyPolicy::default());

    assert!(plan.preview_only);
    assert_eq!(plan.blocked_count, 1);
    let drop_op = plan
        .operations
        .iter()
        .find(|op| op.object == "dbo.TB_ORDER_BACKUP")
        .unwrap();
    assert_eq!(drop_op.risk, RiskLevel::Blocked);
    assert!(drop_op.blocked);
}

#[test]
fn snapshot_roundtrip_and_checksum_verification() {
    let schema = DatabaseSchema::empty(DatabaseEngine::Mssql, "test_db");
    let snap = SchemaSnapshot::new("dev", schema).unwrap();
    assert_eq!(snap.sha256.len(), 64);

    let tmp_path = std::env::temp_dir().join("drift_test_snapshot_roundtrip.json");
    snap.save(&tmp_path).unwrap();

    let loaded = SchemaSnapshot::load(&tmp_path).unwrap();
    assert_eq!(loaded.sha256, snap.sha256);
    assert_eq!(loaded.environment, "dev");

    let _ = std::fs::remove_file(&tmp_path);
}

#[test]
fn default_config_template_parses_with_safe_defaults() {
    let toml_str = DriftConfig::default_template("demo");
    let cfg: DriftConfig = toml::from_str(&toml_str).unwrap();
    assert_eq!(cfg.project.name, "demo");
    assert!(cfg.safety.read_only);
    assert!(!cfg.safety.allow_destructive);
    assert!(!cfg.safety.allow_production_apply);
    assert!(cfg.safety.verify_tls);
    assert!(cfg.environments["prod"].protected);
}
