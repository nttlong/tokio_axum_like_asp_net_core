use dx::sqlite::{Database, SyncMode};
use dx::*;

#[derive(Debug, DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    department: i64,
    salary: i64,
}
#[derive(Debug, DxModel)]
#[dx(table = "bonus")]
struct Bonus {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    employee_id: i64,
    amount: i64,
}
#[derive(Debug, DxModel)]
#[dx(table = "employees")]
struct EmployeeV2 {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    department: i64,
    salary: i64,
    description: Option<String>,
}
dx_query!(
    EMPLOYEES,
    [Employee],
    "SELECT e.id AS id, e.name AS name, e.salary AS salary FROM employees AS e",
    tenant = "tenant_id",
    normalize = "name"
);
dx_query!(
    PAY,
    [Employee, Bonus],
    "SELECT e.id AS id, e.name AS name, e.salary + b.amount AS total FROM employees AS e LEFT JOIN bonus AS b ON e.id = b.employee_id",
    tenant = "tenant_id"
);
dx_query!(
    GROUPS,
    [Employee],
    "SELECT e.department AS department, SUM(e.salary) AS total FROM employees AS e",
    tenant = "tenant_id"
);
dx_query!(
    PARAM,
    [Employee],
    "SELECT e.id AS id FROM employees AS e WHERE e.salary > :minimum",
    tenant = "tenant_id"
);
dx_query!(
    DERIVED,
    [Employee],
    "SELECT q.total AS total FROM (SELECT e.salary + e.department AS total FROM employees AS e) AS q",
    tenant = "tenant_id"
);

fn fixture() -> Database {
    let mut db = Database::memory().unwrap();
    db.sync::<Employee>(SyncMode::Additive).unwrap();
    db.sync::<Bonus>(SyncMode::Additive).unwrap();
    for (tenant, name, salary) in [
        (1, "Nguyễn 100%_", 100),
        (1, "Straße", 200),
        (2, "Secret", 1000),
    ] {
        db.insert(
            &Employee {
                id: 0,
                tenant_id: 999,
                name: name.into(),
                department: 1,
                salary,
            },
            &TenantContext::Field(tenant.into()),
        )
        .unwrap();
    }
    db.insert(
        &Bonus {
            id: 0,
            tenant_id: 1,
            employee_id: 1,
            amount: 10,
        },
        &TenantContext::Field(1.into()),
    )
    .unwrap();
    db.insert(
        &Bonus {
            id: 0,
            tenant_id: 2,
            employee_id: 2,
            amount: 9999,
        },
        &TenantContext::Field(2.into()),
    )
    .unwrap();
    db
}
fn rows(
    db: &Database,
    q: &CompiledQuery,
    request: Request,
) -> Vec<std::collections::BTreeMap<String, Value>> {
    db.query(
        &q.prepare(
            Dialect::Sqlite,
            &[],
            &TenantContext::Field(1.into()),
            &request,
            &AllowAll,
        )
        .unwrap(),
    )
    .unwrap()
}
#[test]
fn static_lineage_and_all_dialects() {
    assert_eq!(PAY.outputs[2].sources.len(), 2);
    assert!(PAY.outputs[2].nullable);
    assert_eq!(PAY.tables.len(), 2);
    assert!(PAY.sql.mssql.contains("[bonus] WHERE [tenant_id]"));
    assert!(PAY.sql.postgres.contains("$1"));
    assert!(PAY.sql.sqlite.contains("?1"));
}
#[test]
fn field_tenant_filters_each_side_of_left_join() {
    let db = fixture();
    let r = rows(&db, &PAY, Request::default());
    assert_eq!(r.len(), 2);
    assert_eq!(r[0]["total"], Value::I64(110));
    assert_eq!(r[1]["total"], Value::Null);
}
#[test]
fn filter_computed_output_and_deny_source_field() {
    let db = fixture();
    let r = rows(
        &db,
        &PAY,
        Request {
            filter: Some(Filter::Gt {
                field: "total".into(),
                value: 100.into(),
            }),
            ..Default::default()
        },
    );
    assert_eq!(r.len(), 1);
    assert!(
        PAY.prepare(
            Dialect::Sqlite,
            &[],
            &TenantContext::Field(1.into()),
            &Request {
                filter: Some(Filter::Gt {
                    field: "amount".into(),
                    value: 1.into()
                }),
                ..Default::default()
            },
            &AllowAll
        )
        .is_err()
    );
}
#[test]
fn unicode_contains_literal_wildcards() {
    let db = fixture();
    for keyword in ["NGUYỄN", "100%_", "NGUYE\u{0302}\u{0303}N"] {
        let r = rows(
            &db,
            &EMPLOYEES,
            Request {
                filter: Some(Filter::Contains {
                    field: "name".into(),
                    value: keyword.into(),
                }),
                ..Default::default()
            },
        );
        assert_eq!(r.len(), 1, "keyword {keyword}");
    }
    let r = rows(
        &db,
        &EMPLOYEES,
        Request {
            filter: Some(Filter::Contains {
                field: "name".into(),
                value: "STRASSE".into(),
            }),
            ..Default::default()
        },
    );
    assert_eq!(r.len(), 1);
}
#[test]
fn query_parameters_are_typed_and_bound() {
    let db = fixture();
    let cmd = PARAM
        .prepare(
            Dialect::Sqlite,
            &[("minimum", 150.into())],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &AllowAll,
        )
        .unwrap();
    assert_eq!(db.query(&cmd).unwrap().len(), 1);
    assert!(!cmd.sql().contains("150"));
}
#[test]
fn auto_group_and_derived_lineage() {
    let db = fixture();
    assert!(GROUPS.auto_group);
    let r = rows(&db, &GROUPS, Request::default());
    assert_eq!(r[0]["total"], Value::I64(300));
    assert_eq!(DERIVED.outputs[0].sources.len(), 2);
    assert_eq!(rows(&db, &DERIVED, Request::default()).len(), 2);
}
struct DenyBonus;
impl Policy for DenyBonus {
    fn allow(&self, _: &str, s: &SourceField, _: Purpose) -> bool {
        s.table != "bonus"
    }
    fn allow_table(&self, _: &str, _: &Table) -> bool {
        true
    }
}
#[test]
fn permission_denies_hidden_join_dependency() {
    assert!(
        PAY.prepare(
            Dialect::Sqlite,
            &[],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &DenyBonus
        )
        .is_err()
    );
}
#[test]
fn missing_tenant_fails_closed() {
    assert!(
        EMPLOYEES
            .prepare(
                Dialect::Sqlite,
                &[],
                &TenantContext::Global,
                &Request::default(),
                &AllowAll
            )
            .is_err()
    );
}
#[test]
fn rejects_unknown_request_keys_and_limits() {
    assert!(serde_json::from_str::<Request>(r#"{"model":"bonus"}"#).is_err());
    assert!(
        EMPLOYEES
            .prepare(
                Dialect::Sqlite,
                &[],
                &TenantContext::Field(1.into()),
                &Request {
                    filter: Some(Filter::In {
                        field: "id".into(),
                        values: vec![]
                    }),
                    ..Default::default()
                },
                &AllowAll
            )
            .is_err()
    );
}
#[test]
fn sync_adds_nullable_column_preserves_rows_and_is_idempotent() {
    let mut db = fixture();
    assert_eq!(
        db.sync::<EmployeeV2>(SyncMode::Additive)
            .unwrap()
            .statements
            .len(),
        2
    );
    assert!(
        db.sync::<EmployeeV2>(SyncMode::Additive)
            .unwrap()
            .statements
            .is_empty()
    );
    assert_eq!(rows(&db, &EMPLOYEES, Request::default()).len(), 2);
}
#[test]
fn transaction_rollback_does_not_commit_inserts() {
    let mut db = fixture();
    let result = db.transaction(|tx| {
        tx.insert(
            &Employee {
                id: 0,
                tenant_id: 1,
                name: "Rolled back".into(),
                department: 1,
                salary: 999,
            },
            &TenantContext::Field(1.into()),
        )?;
        Err::<(), _>(Error::Validation("rollback".into()))
    });
    assert!(result.is_err());
    assert_eq!(rows(&db, &EMPLOYEES, Request::default()).len(), 2);
}
#[test]
fn clone_requests_keep_base_immutable() {
    let db = fixture();
    let a = Request {
        filter: Some(Filter::Gt {
            field: "salary".into(),
            value: 150.into(),
        }),
        ..Default::default()
    };
    let b = Request {
        filter: Some(Filter::Lt {
            field: "salary".into(),
            value: 150.into(),
        }),
        ..a.clone()
    };
    assert_eq!(rows(&db, &EMPLOYEES, a).len(), 1);
    assert_eq!(rows(&db, &EMPLOYEES, b).len(), 1);
    assert_eq!(rows(&db, &EMPLOYEES, Request::default()).len(), 2);
}

dx_query!(
    CASE_PAY,
    [Employee, Bonus],
    "SELECT e.id AS id, CASE WHEN e.salary > 0 THEN e.salary + b.amount ELSE 0 END AS total FROM employees AS e LEFT JOIN bonus AS b ON e.id = b.employee_id",
    tenant = "tenant_id"
);
#[test]
fn case_expression_retains_both_sources() {
    let db = fixture();
    assert_eq!(CASE_PAY.outputs[1].sources.len(), 2);
    assert_eq!(
        rows(&db, &CASE_PAY, Request::default())[0]["total"],
        Value::I64(110)
    );
}
#[test]
fn paging_requires_proven_unique_alias() {
    let tenant = TenantContext::Field(1.into());
    let mut r = Request {
        page: Some(1),
        page_size: Some(1),
        sort: vec![Sort {
            field: "name".into(),
            direction: Direction::Asc,
        }],
        ..Default::default()
    };
    assert!(
        EMPLOYEES
            .prepare(Dialect::Sqlite, &[], &tenant, &r, &AllowAll)
            .is_err()
    );
    r.sort.push(Sort {
        field: "id".into(),
        direction: Direction::Asc,
    });
    assert_eq!(rows(&fixture(), &EMPLOYEES, r).len(), 1);
}
