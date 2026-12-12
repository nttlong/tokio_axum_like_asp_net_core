#![cfg(all(feature = "syntax", feature = "sqlite"))]
use dx::syntax::*;
use dx::*;

#[derive(DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    department: i64,
    salary: i64,
    active: bool,
}
#[derive(DxModel)]
#[dx(table = "bonus")]
struct Bonus {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    employee_id: i64,
    amount: i64,
}
dx_query!(
    STATIC,
    [Employee],
    "SELECT e.id AS id,e.name AS name FROM employees AS e",
    tenant = "tenant_id",
    normalize = "name"
);
fn catalog() -> Catalog {
    let mut c = Catalog::new();
    c.register::<Employee>()
        .unwrap()
        .register::<Bonus>()
        .unwrap();
    c
}
fn fixture() -> dx::sqlite::Database {
    let mut db = dx::sqlite::Database::memory().unwrap();
    db.sync::<Employee>(dx::sqlite::SyncMode::Additive).unwrap();
    db.sync::<Bonus>(dx::sqlite::SyncMode::Additive).unwrap();
    for (id, t, name, salary, active) in [
        (1, 1, "Nguyễn 100%_", 100, true),
        (2, 1, "Straße", 200, false),
        (3, 2, "Secret", 999, true),
    ] {
        db.insert(
            &Employee {
                id,
                tenant_id: t,
                name: name.into(),
                department: 1,
                salary,
                active,
            },
            &TenantContext::Field(t.into()),
        )
        .unwrap();
    }
    db.insert(
        &Bonus {
            id: 1,
            tenant_id: 1,
            employee_id: 1,
            amount: 20,
        },
        &TenantContext::Field(1.into()),
    )
    .unwrap();
    db.insert(
        &Bonus {
            id: 2,
            tenant_id: 2,
            employee_id: 1,
            amount: 900,
        },
        &TenantContext::Field(2.into()),
    )
    .unwrap();
    db
}
fn prepare(q: &CompiledSyntax, r: Request) -> Command {
    q.prepare(
        Dialect::Sqlite,
        &[],
        &TenantContext::Field(1.into()),
        &r,
        &AllowAll,
    )
    .unwrap()
}
#[test]
fn go_dsl_parameters_metadata_and_sql_three_dialects() {
    let ast = analyze("source(employees e), fields(e.id,e.name), filter(e.salary > {{minimum}})")
        .unwrap();
    let query = ast
        .compile(
            "runtime-report",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert_eq!(query.tables(), &[("employees".into(), "e".into())]);
    assert_eq!(query.output_fields()[1].sources[0].column, "name");
    for d in [Dialect::Mssql, Dialect::Postgres, Dialect::Sqlite] {
        let c = query
            .prepare(
                d,
                &[("minimum", 150.into())],
                &TenantContext::Field(1.into()),
                &Request::default(),
                &AllowAll,
            )
            .unwrap();
        assert!(c.sql().contains(&d.quote("employees")));
        assert!(!c.sql().contains("150"));
        assert!(c.values().contains(&150.into()));
    }
    let c = query
        .prepare(
            Dialect::Sqlite,
            &[("minimum", 150.into())],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &AllowAll,
        )
        .unwrap();
    assert_eq!(fixture().query(&c).unwrap().len(), 1);
}
#[test]
fn runtime_matches_static_macro_and_contains_unicode() {
    let q = analyze("source(employees e),fields(e.id,e.name)")
        .unwrap()
        .compile(
            "DYNAMIC",
            &catalog(),
            &CompileOptions {
                tenant_key: Some("tenant_id".into()),
                normalize: vec!["name".into()],
            },
        )
        .unwrap();
    for d in [Dialect::Mssql, Dialect::Postgres, Dialect::Sqlite] {
        assert_eq!(q.sql(d), STATIC.sql.get(d));
    }
    let db = fixture();
    for word in ["NGUYỄN", "100%_", "STRASSE"] {
        let rows = db
            .query(&prepare(
                &q,
                Request {
                    filter: Some(Filter::Contains {
                        field: "name".into(),
                        value: word.into(),
                    }),
                    ..Default::default()
                },
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
    }
}
#[test]
fn joins_formula_lineage_and_field_tenant_each_source() {
    let ast=analyze("source(employees e,bonus b,left(b.employee_id=e.id)),fields(e.id,(e.salary+b.amount) AS total)").unwrap();
    let q = ast
        .compile(
            "pay",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert_eq!(q.output_fields()[1].sources.len(), 2);
    let rows = fixture().query(&prepare(&q, Request::default())).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["total"], Value::I64(120));
    let compact =
        analyze("source(employees.id += bonus.employee_id),fields(employees.id,bonus.amount)")
            .unwrap();
    assert!(
        compact
            .to_sql(Dialect::Postgres)
            .unwrap()
            .contains("LEFT JOIN")
    );
}
#[test]
fn auto_where_having_and_alias_reuse_preserve_or() {
    let q=analyze("source(employees e),fields(e.department AS department,sum(e.salary) AS total,total+1 AS adjusted),filter(e.salary>0 AND (total>100 OR total<10))").unwrap().compile("grouped",&catalog(),&CompileOptions::field_tenant("tenant_id")).unwrap();
    assert!(q.auto_group());
    let sql = q.sql(Dialect::Sqlite);
    assert!(sql.contains(" WHERE "));
    assert!(sql.contains(" HAVING "));
    assert!(sql.contains(" OR "));
    assert!(sql.contains("GROUP BY"));
    let rows = fixture().query(&prepare(&q, Request::default())).unwrap();
    assert_eq!(rows[0]["total"], Value::I64(300));
    assert_eq!(rows[0]["adjusted"], Value::I64(301));
}
#[test]
fn aggregate_only_in_filter_also_groups() {
    let ast =
        analyze("source(employees e),fields(e.department),filter(sum(e.salary)>100)").unwrap();
    let q = ast
        .compile(
            "filter-aggregate",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert!(q.auto_group());
    assert_eq!(
        fixture()
            .query(&prepare(&q, Request::default()))
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn named_subsets_keep_physical_lineage() {
    let ast=analyze("subsets(subsets(source(employees e),fields(e.id,e.salary+1 AS gross)) AS raw),source(raw r),fields(r.id,r.gross AS result),filter(r.gross>100)").unwrap();
    let q = ast
        .compile(
            "nested",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert_eq!(q.output_fields()[1].sources[0].table, "employees");
    assert_eq!(q.output_fields()[1].sources[0].column, "salary");
    assert_eq!(
        fixture()
            .query(&prepare(&q, Request::default()))
            .unwrap()
            .len(),
        2
    );
}
#[test]
fn custom_quotes_comments_and_parameter_styles() {
    let ast=analyze_with_quotes("// source(fake)\nsource({employees} e),fields(e.{name} AS {Họ và tên}),filter(e.id=@id AND e.salary>{{min}}) /* comment */","{}").unwrap();
    let q = ast
        .compile(
            "quoted",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert_eq!(q.output_fields()[0].alias, "Họ và tên");
    let cmd = q
        .prepare(
            Dialect::Sqlite,
            &[("id", 1.into()), ("min", 0.into())],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &AllowAll,
        )
        .unwrap();
    assert_eq!(fixture().query(&cmd).unwrap().len(), 1);
    assert!(
        analyze("source(employees),fields(name AS x),filter(name='{{not_a_parameter}}')").is_ok()
    );
}
#[test]
fn immutable_ast_filters_and_command_survives_drop() {
    let base = analyze("source(employees e),fields(e.id,e.salary)").unwrap();
    let changed = base.filter("e.salary>150").unwrap();
    let a = base
        .compile(
            "base",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    let b = changed
        .compile(
            "changed",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    let db = fixture();
    assert_eq!(db.query(&prepare(&a, Request::default())).unwrap().len(), 2);
    assert_eq!(db.query(&prepare(&b, Request::default())).unwrap().len(), 1);
    let cmd = prepare(&b, Request::default());
    drop(b);
    drop(changed);
    assert_eq!(cmd.query_id(), "changed");
    assert_eq!(db.query(&cmd).unwrap().len(), 1);
}
struct DenyBonus;
impl Policy for DenyBonus {
    fn allow(&self, _: &str, f: &SourceField, _: Purpose) -> bool {
        f.table != "bonus"
    }
    fn allow_table(&self, _: &str, _: &Table) -> bool {
        true
    }
}
#[test]
fn permission_alias_and_parameter_guards() {
    let q=analyze("source(employees e,inner(bonus b,b.employee_id=e.id)),fields(e.id,e.salary+b.amount AS total)").unwrap().compile("secure",&catalog(),&CompileOptions::field_tenant("tenant_id")).unwrap();
    assert!(
        q.prepare(
            Dialect::Sqlite,
            &[],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &DenyBonus
        )
        .is_err()
    );
    for field in ["salary", "e.salary", "amount", "employees.name;DROP"] {
        assert!(
            q.prepare(
                Dialect::Sqlite,
                &[],
                &TenantContext::Field(1.into()),
                &Request {
                    filter: Some(Filter::Eq {
                        field: field.into(),
                        value: 1.into()
                    }),
                    ..Default::default()
                },
                &AllowAll
            )
            .is_err()
        );
    }
    assert!(
        q.prepare(
            Dialect::Sqlite,
            &[],
            &TenantContext::Global,
            &Request::default(),
            &AllowAll
        )
        .is_err()
    );
    assert!(
        q.prepare(
            Dialect::Sqlite,
            &[("__dx_tenant", 2.into())],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &AllowAll
        )
        .is_err()
    );
}
#[test]
fn unknown_models_fields_types_and_unsupported_input_fail_closed() {
    for text in [
        "source(employees),fields(missing)",
        "source(employees),fields(name+1 AS bad)",
        "source(employees),fields(id),filter(name=10)",
        "source(employees),fields(id),filter(salary)",
    ] {
        assert!(
            analyze(text)
                .unwrap()
                .compile("bad", &catalog(), &CompileOptions::default())
                .is_err(),
            "{text}"
        );
    }
    for text in [
        "source(employees),fields(id);DROP TABLE employees",
        "source(employees,bonus),fields(id)",
        "source(employees),fields(sum(salary))",
        "source(employees),fields(id),unsafe_sql(x)",
        "source(employees),fields(avg(salary) AS a)",
    ] {
        assert!(
            analyze(text)
                .and_then(|a| a.compile("bad", &catalog(), &CompileOptions::default()))
                .is_err(),
            "{text}"
        );
    }
    assert!(
        analyze("source(employees),fields(id)")
            .unwrap()
            .compile("bad", &Catalog::new(), &CompileOptions::default())
            .is_err()
    );
}
#[test]
fn manual_catalog_no_orm_and_schema_routing() {
    let mut c = Catalog::new();
    c.table(
        "report_view",
        vec![
            ColumnDef::new("id", DataType::I64).primary(),
            ColumnDef::new("title", DataType::Text),
        ],
    )
    .unwrap();
    let q = analyze("source(report_view r),fields(r.id,r.title)")
        .unwrap()
        .compile("manual", &c, &CompileOptions::default())
        .unwrap();
    let mut tenants = TenantRegistry::new();
    tenants.register_schema("acme", "tenant_acme").unwrap();
    let scope = tenants.resolve("acme").unwrap();
    for d in [Dialect::Mssql, Dialect::Postgres] {
        let cmd = q
            .prepare(d, &[], &scope, &Request::default(), &AllowAll)
            .unwrap();
        assert!(cmd.sql().contains(&format!(
            "{}.{}",
            d.quote("tenant_acme"),
            d.quote("report_view")
        )));
    }
    assert!(
        q.prepare(Dialect::Sqlite, &[], &scope, &Request::default(), &AllowAll)
            .is_err()
    );
}

#[test]
fn right_full_and_compact_join_execution() {
    let db = fixture();
    db.insert(
        &Bonus {
            id: 3,
            tenant_id: 1,
            employee_id: 99,
            amount: 50,
        },
        &TenantContext::Field(1.into()),
    )
    .unwrap();
    for (kind, count) in [("right", 2), ("full", 3)] {
        let dsl =
            format!("source(employees e,bonus b,{kind}(b.employee_id=e.id)),fields(e.id,b.amount)");
        let q = analyze(&dsl)
            .unwrap()
            .compile(kind, &catalog(), &CompileOptions::field_tenant("tenant_id"))
            .unwrap();
        let rows = db.query(&prepare(&q, Request::default())).unwrap();
        assert_eq!(rows.len(), count);
        assert!(q.output_fields()[0].nullable);
    }
    let q = analyze("source(employees.id += bonus.employee_id),fields(employees.id,bonus.amount)")
        .unwrap()
        .compile(
            "compact",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert_eq!(db.query(&prepare(&q, Request::default())).unwrap().len(), 2);
}
#[test]
fn paging_type_conflicts_case_and_boolean_sql() {
    let ast=analyze("source(employees e),fields(e.id,IF(e.active,e.salary,0) AS result),filter(e.active AND true)").unwrap();
    let q = ast
        .compile(
            "conditional",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert!(q.sql(Dialect::Postgres).contains("TRUE"));
    assert!(q.sql(Dialect::Mssql).contains("[e].[active] = 1"));
    let req = Request {
        page: Some(1),
        page_size: Some(1),
        sort: vec![Sort {
            field: "id".into(),
            direction: Direction::Asc,
        }],
        ..Default::default()
    };
    assert_eq!(fixture().query(&prepare(&q, req)).unwrap().len(), 1);
    assert!(
        analyze("source(employees e),fields(e.id),filter(e.salary={{x}} AND e.name={{x}})")
            .unwrap()
            .compile(
                "conflicting-param",
                &catalog(),
                &CompileOptions::field_tenant("tenant_id")
            )
            .is_err()
    );
    let q = analyze("source(employees),fields(id),filter(id={{id}})")
        .unwrap()
        .compile(
            "typed",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    for bindings in [
        vec![],
        vec![("id", Value::Text("1".into()))],
        vec![("id", 1.into()), ("id", 2.into())],
    ] {
        assert!(
            q.prepare(
                Dialect::Sqlite,
                &bindings,
                &TenantContext::Field(1.into()),
                &Request::default(),
                &AllowAll
            )
            .is_err()
        );
    }
}
#[test]
fn bounded_input_and_alias_expansion_fail_without_panics() {
    let mut fields = String::from("salary AS a0");
    for i in 1..30 {
        fields += &format!(",a{}+a{} AS a{i}", i - 1, i - 1);
    }
    assert!(analyze(&format!("source(employees),fields({fields})")).is_err());
    assert!(
        analyze(&format!(
            "source(employees),fields(id),filter({}id=1{})",
            "(".repeat(80),
            ")".repeat(80)
        ))
        .is_err()
    );
    assert!(analyze(&"x".repeat(65537)).is_err());
    assert!(analyze_sql("SELECT id FROM employees;DELETE FROM employees", "").is_err());
}

dx_query!(
    OUTER_DERIVED,
    [Employee, Bonus],
    "SELECT e.id AS id,b.amount AS amount FROM employees e LEFT JOIN (SELECT b.employee_id AS employee_id,b.amount AS amount FROM bonus b) b ON e.id=b.employee_id",
    tenant = "tenant_id"
);
#[test]
fn derived_outer_join_nullability_matches_runtime_and_macro() {
    let ast=analyze("subsets(subsets(source(bonus b),fields(b.employee_id,b.amount)) AS bset),source(employees e,bset b,left(b.employee_id=e.id)),fields(e.id,b.amount,ISNULL(b.amount,0) AS fallback)").unwrap();
    let query = ast
        .compile(
            "outer-derived",
            &catalog(),
            &CompileOptions::field_tenant("tenant_id"),
        )
        .unwrap();
    assert!(query.output_fields()[1].nullable);
    assert!(!query.output_fields()[2].nullable);
    assert!(OUTER_DERIVED.outputs[1].nullable);
    let mut rows = fixture()
        .query(&prepare(&query, Request::default()))
        .unwrap();
    rows.sort_by_key(|r| if let Value::I64(i) = r["id"] { i } else { 0 });
    assert_eq!(rows[1]["amount"], Value::Null);
    assert_eq!(rows[1]["fallback"], Value::I64(0));
}

#[test]
fn parameterized_group_expressions_compile_without_inlining_values() {
    let query = analyze(
        "source(employees e),fields(e.salary+{{increment}} AS shifted,sum(e.salary) AS total)",
    )
    .unwrap()
    .compile(
        "group-param",
        &catalog(),
        &CompileOptions::field_tenant("tenant_id"),
    )
    .unwrap();
    let command = query
        .prepare(
            Dialect::Sqlite,
            &[("increment", 10.into())],
            &TenantContext::Field(1.into()),
            &Request::default(),
            &AllowAll,
        )
        .unwrap();
    assert!(!command.sql().contains("10"));
    assert_eq!(fixture().query(&command).unwrap().len(), 2);
}
