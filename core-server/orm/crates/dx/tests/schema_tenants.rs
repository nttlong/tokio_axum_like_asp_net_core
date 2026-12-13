use dx::*;

#[derive(DxModel)]
#[dx(table = "dx_schema_employees")]
struct Employee {
    #[dx(primary_key)]
    id: i64,
    name: String,
    salary: i64,
    #[dx(version)]
    version: i64,
}
#[derive(DxModel)]
#[dx(table = "dx_schema_employees")]
struct EmployeeV2 {
    #[dx(primary_key)]
    id: i64,
    name: String,
    salary: i64,
    #[dx(version)]
    version: i64,
    description: Option<String>,
}
#[derive(DxModel)]
#[dx(table = "dx_schema_bonus")]
struct Bonus {
    #[dx(primary_key)]
    id: i64,
    employee_id: i64,
    amount: i64,
}
dx_query!(
    ROWS,
    [Employee],
    "SELECT e.id AS id,e.name AS name,e.version AS version FROM dx_schema_employees AS e",
    normalize = "name"
);
dx_query!(
    PAY,
    [Employee, Bonus],
    "SELECT e.id AS id,e.salary + b.amount AS total FROM dx_schema_employees AS e LEFT JOIN dx_schema_bonus AS b ON e.id = b.employee_id"
);
dx_query!(
    DERIVED,
    [Employee, Bonus],
    "SELECT q.id AS id,q.total AS total FROM (SELECT e.id AS id,e.salary + b.amount AS total FROM dx_schema_employees AS e INNER JOIN dx_schema_bonus AS b ON e.id = b.employee_id) AS q"
);
// A string which looks like a table name must remain a string, not become a route.
dx_query!(
    LITERAL,
    [Employee],
    "SELECT e.id AS id,'dx_schema_employees' AS label FROM dx_schema_employees AS e"
);

fn contexts() -> (TenantContext, TenantContext) {
    let mut r = TenantRegistry::new();
    r.register_schema("a", "dxrt_contract_a").unwrap();
    r.register_schema("b", "dxrt_contract_b").unwrap();
    (r.resolve("a").unwrap(), r.resolve("b").unwrap())
}
#[test]
fn registry_rejects_untrusted_names_duplicate_assignments_and_unknown_tenants() {
    let mut r = TenantRegistry::new();
    for name in [
        "",
        "public",
        "dbo",
        "sys",
        "pg_temp",
        "db_owner",
        "information_schema",
        "TenantA",
        "a.b",
        "a; DROP SCHEMA public",
        "a'",
        "a]",
        "a\"",
        "a b",
        "1tenant",
    ] {
        assert!(r.register_schema("a", name).is_err(), "{name}");
    }
    assert!(r.register_schema("", "dxrt_valid").is_err());
    assert!(r.register_schema("a", &"x".repeat(64)).is_err());
    r.register_schema("a", "dxrt_valid").unwrap();
    assert!(r.register_schema("a", "dxrt_other").is_err());
    assert!(r.register_schema("b", "dxrt_valid").is_err());
    assert!(r.resolve("b").is_err());
}
#[test]
fn compiled_slots_qualify_every_source_and_leave_literals_and_lineage_unchanged() {
    let (a, b) = contexts();
    for d in [Dialect::Mssql, Dialect::Postgres] {
        let c = DERIVED
            .prepare(d, &[], &a, &Request::default(), &AllowAll)
            .unwrap();
        assert!(c.sql().contains(&format!(
            "{}.{}",
            d.quote("dxrt_contract_a"),
            d.quote("dx_schema_employees")
        )));
        assert!(c.sql().contains(&format!(
            "{}.{}",
            d.quote("dxrt_contract_a"),
            d.quote("dx_schema_bonus")
        )));
        assert!(!c.sql().contains("dxrt_contract_b"));
        assert_eq!(c.tenant_context(), Some(&a));
        assert_eq!(c.dialect(), Some(d));
        assert_eq!(DERIVED.outputs[1].sources.len(), 2);
        assert_eq!(DERIVED.tables.len(), 2);
        let literal = LITERAL
            .prepare(d, &[], &b, &Request::default(), &AllowAll)
            .unwrap();
        assert!(literal.sql().contains("'dx_schema_employees' AS"));
    }
    assert!(
        ROWS.prepare(Dialect::Sqlite, &[], &a, &Request::default(), &AllowAll)
            .is_err()
    );
    // FE cannot submit a schema or tenant via filter/sort request payload.
    assert!(serde_json::from_str::<Request>(r#"{"schema":"other"}"#).is_err());
}
#[test]
fn model_writes_and_schema_plans_share_the_selected_qualified_table() {
    let (a, _) = contexts();
    let item = Employee {
        id: 1,
        name: "Nguyễn".into(),
        salary: 100,
        version: 0,
    };
    for d in [Dialect::Mssql, Dialect::Postgres] {
        let target = tenant_table(d, Employee::META.table, &a).unwrap();
        for c in [
            model_ops::insert(&item, d, &a).unwrap(),
            model_ops::update(&item, d, &a, Some(0)).unwrap(),
            model_ops::delete(&item, d, &a).unwrap(),
        ] {
            assert!(c.sql().contains(&target));
            assert_eq!(c.tenant_context(), Some(&a));
        }
        let plan = schema::plan_in(&Employee::META, d, None, false, &a).unwrap();
        assert!(plan.statements[0].starts_with(&format!("CREATE TABLE {target}")));
    }
}

#[cfg(feature = "servers")]
mod real {
    use super::*;
    use dx::servers::*;

    fn urls() -> (url::Url, url::Url) {
        let path = std::env::var("DX_TEST_CONFIG").unwrap_or_else(|_| "D:/bk/gx/dbtest.txt".into());
        let text = std::fs::read_to_string(path).expect("local DB test file missing");
        let find = |prefix: &str| {
            text.lines()
                .find(|l| l.trim().starts_with(prefix))
                .and_then(|l| url::Url::parse(l.trim()).ok())
                .expect("DB URL missing; details redacted")
        };
        (find("sqlserver://"), find("postgresql://"))
    }
    fn unique_contexts() -> (TenantContext, TenantContext) {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let prefix = format!("dxrt_{}_{}", std::process::id(), n);
        let mut r = TenantRegistry::new();
        r.register_schema("a", &format!("{prefix}_a")).unwrap();
        r.register_schema("b", &format!("{prefix}_b")).unwrap();
        (r.resolve("a").unwrap(), r.resolve("b").unwrap())
    }
    fn exercise<D: TenantDriver>(db: &mut D, a: &TenantContext, b: &TenantContext) -> Result<()> {
        let db_dialect = db.dialect();
        for (ctx, name, salary, bonus) in [(a, "Nguyễn A", 100, 10), (b, "Tenant B", 900, 99)] {
            let mut s = TenantSession::new(db, ctx)?;
            assert_eq!(s.sync::<Employee>()?.statements.len(), 1);
            assert_eq!(s.sync::<Bonus>()?.statements.len(), 1);
            assert!(s.sync::<Employee>()?.statements.is_empty());
            assert_eq!(
                s.insert(&Employee {
                    id: 1,
                    name: name.into(),
                    salary,
                    version: 999
                })?,
                1
            );
            assert_eq!(
                s.insert(&Bonus {
                    id: 1,
                    employee_id: 1,
                    amount: bonus
                })?,
                1
            );
            let c = s.prepare(&PAY, &[], &Request::default(), &AllowAll)?;
            assert_eq!(s.query(&c)?[0]["total"], Value::I64(salary + bonus));
            let c = s.prepare(&DERIVED, &[], &Request::default(), &AllowAll)?;
            assert_eq!(s.query(&c)?[0]["total"], Value::I64(salary + bonus));
        }
        // Captured commands retain their original tenant and cannot be replayed through another session.
        let mut sa = TenantSession::new(db, a)?;
        let ca = sa.prepare(&ROWS, &[], &Request::default(), &AllowAll)?;
        assert_eq!(sa.sync::<EmployeeV2>()?.statements.len(), 2);
        assert!(sa.sync::<EmployeeV2>()?.statements.is_empty());
        let failed = sa.transaction(|tx| {
            tx.update(
                &Employee {
                    id: 1,
                    name: "Rollback".into(),
                    salary: 7,
                    version: 0,
                },
                Some(0),
            )?;
            Err::<(), _>(Error::Conflict)
        });
        assert!(failed.is_err());
        sa.transaction(|tx| {
            assert!(matches!(
                tx.transaction(|_| Ok(())),
                Err(Error::Unsupported(_))
            ));
            assert!(matches!(tx.sync::<Employee>(), Err(Error::Unsupported(_))));
            Ok(())
        })?;
        assert_eq!(sa.query(&ca)?[0]["name"], Value::Text("Nguyễn A".into()));
        assert!(
            sa.execute(&Command::trusted_setup(
                "DELETE FROM dx_schema_employees".into(),
                vec![]
            ))
            .is_err()
        );
        // Additive sync of A did not alter B. B still needs both new columns.
        let mut sb = TenantSession::new(db, b)?;
        assert!(sb.query(&ca).is_err());
        let wrong_dialect = if db_dialect == Dialect::Postgres {
            Dialect::Mssql
        } else {
            Dialect::Postgres
        };
        let wrong = ROWS.prepare(wrong_dialect, &[], b, &Request::default(), &AllowAll)?;
        assert!(matches!(sb.query(&wrong), Err(Error::Denied(_))));
        assert_eq!(sb.sync::<EmployeeV2>()?.statements.len(), 2);
        let cb = sb.prepare(&ROWS, &[], &Request::default(), &AllowAll)?;
        assert_eq!(sb.query(&cb)?[0]["name"], Value::Text("Tenant B".into()));
        let item = Employee {
            id: 1,
            name: "Changed A".into(),
            salary: 200,
            version: 0,
        };
        let mut sa = TenantSession::new(db, a)?;
        assert_eq!(sa.update(&item, Some(0))?, 1);
        assert_eq!(sa.update(&item, Some(0))?, 0);
        let req = Request {
            filter: Some(Filter::Contains {
                field: "name".into(),
                value: "CHANGED A".into(),
            }),
            ..Default::default()
        };
        let ca = sa.prepare(&ROWS, &[], &req, &AllowAll)?;
        assert_eq!(sa.query(&ca)?.len(), 1);
        assert_eq!(sa.delete(&item)?, 1);
        assert!(sa.query(&ca)?.is_empty());
        let mut sb = TenantSession::new(db, b)?;
        assert_eq!(sb.query(&cb)?.len(), 1);
        Ok(())
    }
    fn cleanup<D: TenantDriver>(db: &mut D, contexts: &[&TenantContext]) -> Result<()> {
        let d = db.dialect();
        for ctx in contexts {
            let schema = schema_name(ctx, d)?.unwrap();
            assert!(schema.starts_with("dxrt_"));
            // Drop only the exact fixture tables; no CASCADE or deletion of unknown objects.
            for table in ["dx_schema_bonus", "dx_schema_employees"] {
                db.execute_command(&Command::trusted_setup(
                    format!("DROP TABLE IF EXISTS {}", tenant_table(d, table, ctx)?),
                    vec![],
                ))?;
            }
            let sql = match d {
                Dialect::Postgres => format!("DROP SCHEMA IF EXISTS {}", d.quote(schema)),
                Dialect::Mssql => format!(
                    "IF SCHEMA_ID(N'{schema}') IS NOT NULL EXEC(N'DROP SCHEMA {}')",
                    d.quote(schema)
                ),
                _ => unreachable!(),
            };
            db.execute_command(&Command::trusted_setup(sql, vec![]))?;
        }
        Ok(())
    }
    fn run<D: TenantDriver>(db: &mut D) {
        let (a, b) = unique_contexts();
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(db, &a, &b)));
        let cleaned = cleanup(db, &[&a, &b]);
        cleaned.expect("fixture cleanup failed");
        match result {
            Ok(r) => r.unwrap(),
            Err(p) => std::panic::resume_unwind(p),
        }
    }
    #[test]
    #[ignore = "requires explicit local DB test configuration and CREATE SCHEMA permission"]
    fn postgres_schema_tenants() {
        let (_, url) = urls();
        let mut db =
            Postgres::connect(url.as_str()).expect("PostgreSQL connection failed; URL redacted");
        run(&mut db);
    }
    #[test]
    #[ignore = "requires explicit local DB test configuration and CREATE SCHEMA permission"]
    fn mssql_schema_tenants() {
        let (url, _) = urls();
        let mut config = MssqlConfig::new();
        config.host(url.host_str().expect("MSSQL host missing"));
        config.port(url.port().unwrap_or(1433));
        config.authentication(MssqlAuth::sql_server(
            url_decode(url.username()),
            url_decode(url.password().unwrap_or("")),
        ));
        for (k, v) in url.query_pairs() {
            if k.eq_ignore_ascii_case("database") {
                config.database(v.as_ref());
            }
        }
        config.trust_cert();
        let mut db = Mssql::connect(config).expect("MSSQL connection failed; credentials redacted");
        run(&mut db);
    }
}

#[cfg(feature = "servers")]
fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).expect("credentials must be UTF-8")
}
