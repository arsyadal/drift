use dbdrift_core::config::{DiffPolicy, DriftConfig, SafetyPolicy};
use dbdrift_core::diff::{compare_schemas, DiffStatus};
use dbdrift_core::model::{
    AgentJobDef, AgentJobStepDef, ColumnDef, DatabaseEngine, DatabaseSchema, IndexColumn, IndexDef,
    ObjectKind, PrimaryKeyDef, ProgrammableObject, TableDef,
};
use dbdrift_core::planner::{build_plan_with_dependencies, RiskLevel};
use dbdrift_core::snapshot::SchemaSnapshot;
use dbdrift_core::sqlgen::generate_scripts;
use std::collections::BTreeMap;

fn synthetic_dev_schema() -> DatabaseSchema {
    let mut schema = DatabaseSchema::empty(DatabaseEngine::Mssql, "app_orders_dev");
    schema.tables.push(TableDef {
        schema: "dbo".into(),
        name: "TB_ORDER".into(),
        columns: vec![
            ColumnDef {
                name: "ORDER_ID".into(),
                ordinal: 1,
                data_type: "bigint".into(),
                max_length: Some(8),
                precision: Some(19),
                scale: Some(0),
                nullable: false,
                default_value: None,
                is_identity: true,
            },
            ColumnDef {
                name: "QTY".into(),
                ordinal: 2,
                data_type: "decimal".into(),
                max_length: Some(9),
                precision: Some(18),
                scale: Some(2),
                nullable: false,
                default_value: Some("((0))".into()),
                is_identity: false,
            },
        ],
        primary_key: Some(PrimaryKeyDef {
            name: "PK_TB_ORDER".into(),
            columns: vec!["ORDER_ID".into()],
        }),
        foreign_keys: vec![],
        constraints: vec![],
    });
    schema.tables.push(TableDef {
        schema: "dbo".into(),
        name: "TB_PART".into(),
        columns: vec![ColumnDef {
            name: "PART_NO".into(),
            ordinal: 1,
            data_type: "nvarchar".into(),
            max_length: Some(64),
            precision: Some(0),
            scale: Some(0),
            nullable: false,
            default_value: None,
            is_identity: false,
        }],
        primary_key: Some(PrimaryKeyDef {
            name: "PK_TB_PART".into(),
            columns: vec!["PART_NO".into()],
        }),
        foreign_keys: vec![],
        constraints: vec![],
    });
    schema.indexes.push(IndexDef {
        schema: "dbo".into(),
        table_name: "TB_ORDER".into(),
        name: "IX_ORDER_STATUS".into(),
        is_unique: false,
        is_clustered: false,
        key_columns: vec![IndexColumn {
            name: "QTY".into(),
            descending: false,
        }],
        included_columns: vec![],
        filter_definition: None,
    });
    schema.procedures.push(ProgrammableObject {
        schema: "dbo".into(),
        name: "SP_REGISTER_ORDER".into(),
        definition: Some(
            "CREATE PROCEDURE dbo.SP_REGISTER_ORDER AS SELECT o.QTY FROM dbo.TB_ORDER o LEFT JOIN dbo.TB_PART p ON o.ORDER_ID = p.PART_NO;".into(),
        ),
        definition_accessible: true,
        parameters: vec![],
        options: BTreeMap::new(),
    });
    schema.procedures.push(ProgrammableObject {
        schema: "dbo".into(),
        name: "SP_PROCESS_ORDER".into(),
        definition: Some(
            "CREATE PROCEDURE dbo.SP_PROCESS_ORDER AS UPDATE dbo.TB_ORDER SET QTY = 1 WHERE ORDER_ID = 1;".into(),
        ),
        definition_accessible: true,
        parameters: vec![],
        options: BTreeMap::new(),
    });
    schema.views.push(ProgrammableObject {
        schema: "dbo".into(),
        name: "VW_ORDER_SUMMARY".into(),
        definition: Some("CREATE VIEW dbo.VW_ORDER_SUMMARY AS SELECT COUNT(*) AS CNT FROM dbo.TB_ORDER;".into()),
        definition_accessible: true,
        parameters: vec![],
        options: BTreeMap::new(),
    });
    schema
}

fn synthetic_prod_schema() -> DatabaseSchema {
    let mut schema = synthetic_dev_schema();
    schema.database_name = "app_orders_prod".into();
    schema.tables[0].columns[1].data_type = "int".into();
    schema.tables[0].columns[1].precision = Some(10);
    schema.tables[0].columns[1].scale = Some(0);
    schema.tables.push(TableDef {
        schema: "dbo".into(),
        name: "TB_ORDER_BACKUP".into(),
        columns: vec![ColumnDef {
            name: "ORDER_ID".into(),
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
        foreign_keys: vec![],
        constraints: vec![],
    });
    schema.indexes.clear();
    schema.procedures[0].definition = Some(
        "CREATE PROCEDURE dbo.SP_REGISTER_ORDER AS SELECT o.QTY FROM dbo.TB_ORDER o INNER JOIN dbo.TB_PART p ON o.ORDER_ID = p.PART_NO;".into(),
    );
    schema.procedures[1].definition = Some(
        "CREATE PROCEDURE dbo.SP_PROCESS_ORDER AS UPDATE dbo.TB_ORDER SET QTY = 2 WHERE ORDER_ID = 1;".into(),
    );
    schema
}

#[test]
fn schema_diff_is_deterministic_and_accurate() {
    let dev = synthetic_dev_schema();
    let prod = synthetic_prod_schema();

    let report1 = compare_schemas(
        "dev",
        "prod",
        true,
        &dev,
        &prod,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        None,
    );
    let report2 = compare_schemas(
        "dev",
        "prod",
        true,
        &dev,
        &prod,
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
    let dev = synthetic_dev_schema();
    let prod = synthetic_prod_schema();

    let report = compare_schemas(
        "dev",
        "prod",
        true,
        &dev,
        &prod,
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
    let dev = synthetic_dev_schema();
    let prod = synthetic_prod_schema();

    let report = compare_schemas(
        "dev",
        "prod",
        true,
        &dev,
        &prod,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        None,
    );
    let plan = build_plan_with_dependencies(&report, Some(&dev), &SafetyPolicy::default());

    assert!(plan.preview_only);
    assert_eq!(plan.blocked_count, 1);
    let drop_op = plan
        .operations
        .iter()
        .find(|op| op.object == "dbo.TB_ORDER_BACKUP")
        .unwrap();
    assert_eq!(drop_op.risk, RiskLevel::Blocked);
    assert!(drop_op.blocked);

    // Verify forward & rollback SQL generation
    let scripts = generate_scripts(&plan, &dev, &prod);
    assert!(scripts.forward_sql.contains("CREATE NONCLUSTERED INDEX [IX_ORDER_STATUS]"));
    assert!(scripts.forward_sql.contains("CREATE OR ALTER PROCEDURE dbo.SP_REGISTER_ORDER"));
    assert!(scripts.forward_sql.contains("[BLOCKED BY SAFETY POLICY]"));
    assert!(scripts.rollback_sql.contains("DROP INDEX [IX_ORDER_STATUS]"));
    assert!(scripts.rollback_sql.contains("INNER JOIN"));
}

#[test]
fn agent_job_differences_are_detected() {
    let mut dev = DatabaseSchema::empty(DatabaseEngine::Mssql, "dev");
    let mut prod = DatabaseSchema::empty(DatabaseEngine::Mssql, "prod");

    dev.agent_jobs.push(AgentJobDef {
        name: "JOB_NIGHTLY_ORDER_SYNC".into(),
        enabled: true,
        description: Some("Sync orders".into()),
        steps: vec![AgentJobStepDef {
            step_id: 1,
            step_name: "Run SP".into(),
            subsystem: "TSQL".into(),
            database_name: Some("app_orders".into()),
            command: "EXEC dbo.SP_PROCESS_ORDER @Mode = 'FULL'".into(),
        }],
        schedules: vec![],
        accessible: true,
    });
    prod.agent_jobs.push(AgentJobDef {
        name: "JOB_NIGHTLY_ORDER_SYNC".into(),
        enabled: true,
        description: Some("Sync orders".into()),
        steps: vec![AgentJobStepDef {
            step_id: 1,
            step_name: "Run SP".into(),
            subsystem: "TSQL".into(),
            database_name: Some("app_orders".into()),
            command: "EXEC dbo.SP_PROCESS_ORDER @Mode = 'DELTA'".into(),
        }],
        schedules: vec![],
        accessible: true,
    });

    let report = compare_schemas(
        "dev",
        "prod",
        true,
        &dev,
        &prod,
        &DiffPolicy::default(),
        &BTreeMap::new(),
        Some(&[ObjectKind::AgentJob]),
    );
    assert_eq!(report.summary.modified, 1);
    assert_eq!(report.objects[0].kind, ObjectKind::AgentJob);
}

#[test]
fn snapshot_roundtrip_and_checksum_verification() {
    let schema = DatabaseSchema::empty(DatabaseEngine::Mssql, "test_db");
    let snap = SchemaSnapshot::new("dev", schema).unwrap();
    assert_eq!(snap.sha256.len(), 64);

    let tmp_path = std::env::temp_dir().join("dbdrift_test_snapshot_roundtrip.json");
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
