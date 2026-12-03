use criterion::{black_box, criterion_group, criterion_main, Criterion};
use dbdrift_core::config::DiffPolicy;
use dbdrift_core::diff::compare_schemas;
use dbdrift_core::model::{
    ColumnDef, DatabaseEngine, DatabaseSchema, PrimaryKeyDef, ProgrammableObject, TableDef,
};
use std::collections::BTreeMap;

fn generate_1000_object_schema(db: &str, mutate: bool) -> DatabaseSchema {
    let mut schema = DatabaseSchema::empty(DatabaseEngine::Mssql, db);

    for i in 0..500 {
        schema.tables.push(TableDef {
            schema: "dbo".into(),
            name: format!("TB_ENTITY_{i:04}"),
            columns: vec![
                ColumnDef {
                    name: "ID".into(),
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
                    name: "CODE".into(),
                    ordinal: 2,
                    data_type: if mutate && i % 50 == 0 {
                        "nvarchar".into()
                    } else {
                        "varchar".into()
                    },
                    max_length: Some(64),
                    precision: Some(0),
                    scale: Some(0),
                    nullable: false,
                    default_value: None,
                    is_identity: false,
                },
            ],
            primary_key: Some(PrimaryKeyDef {
                name: format!("PK_TB_ENTITY_{i:04}"),
                columns: vec!["ID".into()],
            }),
            foreign_keys: vec![],
            constraints: vec![],
        });
    }

    for i in 0..500 {
        let join = if mutate && i % 25 == 0 {
            "LEFT JOIN"
        } else {
            "INNER JOIN"
        };
        schema.procedures.push(ProgrammableObject {
            schema: "dbo".into(),
            name: format!("SP_PROCESS_{i:04}"),
            definition: Some(format!(
                "CREATE PROCEDURE dbo.SP_PROCESS_{i:04}\nAS\nBEGIN\n  SELECT a.ID FROM dbo.TB_ENTITY_{i:04} a {join} dbo.TB_ENTITY_0000 b ON a.ID = b.ID;\nEND"
            )),
            definition_accessible: true,
            parameters: vec![],
            options: BTreeMap::new(),
        });
    }

    schema.sort_deterministic();
    schema
}

fn bench_compare_1000_objects(c: &mut Criterion) {
    let src = generate_1000_object_schema("bench_dev", true);
    let tgt = generate_1000_object_schema("bench_prod", false);
    let policy = DiffPolicy::default();
    let mappings = BTreeMap::new();

    c.bench_function("compare_1000_schema_objects", |b| {
        b.iter(|| {
            compare_schemas(
                "dev",
                "prod",
                true,
                black_box(&src),
                black_box(&tgt),
                &policy,
                &mappings,
                None,
            )
        })
    });
}

criterion_group!(benches, bench_compare_1000_objects);
criterion_main!(benches);
