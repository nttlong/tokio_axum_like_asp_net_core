#![cfg(feature = "servers")]
use dx::servers::*;
use dx::*;

#[derive(DxModel)]
#[dx(table = "#dxr_employees")]
struct Employee {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    salary: i64,
}
#[derive(DxModel)]
#[dx(table = "#dxr_bonus")]
struct Bonus {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    employee_id: i64,
    amount: i64,
}
#[derive(DxModel)]
#[dx(table = "#dxr_sync")]
struct SyncV1 {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    #[dx(version)]
    version: i64,
}
#[derive(DxModel)]
#[dx(table = "#dxr_sync")]
struct SyncV2 {
    #[dx(primary_key)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    #[dx(version)]
    version: i64,
    description: Option<String>,
}
dx_query!(
    SYNC_ROWS,
    [SyncV1],
    "SELECT s.id AS id,s.name AS name,s.version AS version FROM `#dxr_sync` AS s",
    tenant = "tenant_id",
    normalize = "name"
);
dx_query!(
    PAY,
    [Employee, Bonus],
    "SELECT e.id AS id, e.name AS name, e.salary + b.amount AS total FROM `#dxr_employees` AS e LEFT JOIN `#dxr_bonus` AS b ON e.id = b.employee_id",
    tenant = "tenant_id"
);
dx_query!(
    GROUPED,
    [Employee],
    "SELECT e.tenant_id AS tenant, SUM(e.salary) AS total FROM `#dxr_employees` AS e",
    tenant = "tenant_id"
);
dx_query!(
    FILTERED,
    [Employee],
    "SELECT e.id AS id FROM `#dxr_employees` AS e WHERE e.salary > :minimum",
    tenant = "tenant_id"
);

fn urls() -> (url::Url, url::Url) {
    let path = std::env::var("DX_TEST_CONFIG").unwrap_or_else(|_| "D:/bk/gx/dbtest.txt".into());
    let text =
        std::fs::read_to_string(path).expect("DX_TEST_CONFIG must point to the local DB test file");
    let find = |prefix: &str| {
        text.lines()
            .find(|l| l.trim().starts_with(prefix))
            .and_then(|l| url::Url::parse(l.trim()).ok())
            .expect("database URL missing; details redacted")
    };
    (find("sqlserver://"), find("postgresql://"))
}
fn request() -> Request {
    Request {
        filter: Some(Filter::Gt {
            field: "total".into(),
            value: 100.into(),
        }),
        sort: vec![Sort {
            field: "id".into(),
            direction: Direction::Asc,
        }],
        ..Default::default()
    }
}
fn commands(d: Dialect) -> (Command, Command, Command) {
    let t = TenantContext::Field(1.into());
    (
        PAY.prepare(d, &[], &t, &request(), &AllowAll).unwrap(),
        GROUPED
            .prepare(d, &[], &t, &Request::default(), &AllowAll)
            .unwrap(),
        FILTERED
            .prepare(
                d,
                &[("minimum", 150.into())],
                &t,
                &Request::default(),
                &AllowAll,
            )
            .unwrap(),
    )
}

#[test]
#[ignore = "requires explicit local DB test configuration"]
fn postgres_real_database() {
    let (_, url) = urls();
    let mut db =
        Postgres::connect(url.as_str()).expect("PostgreSQL connection failed; URL redacted");
    // TEMP objects are session-owned, do not touch existing customer tables.
    db.setup_batch("CREATE TEMP TABLE \"#dxr_employees\"(id BIGINT PRIMARY KEY,tenant_id BIGINT NOT NULL,name TEXT NOT NULL,salary BIGINT NOT NULL); CREATE TEMP TABLE \"#dxr_bonus\"(id BIGINT PRIMARY KEY,tenant_id BIGINT NOT NULL,employee_id BIGINT NOT NULL,amount BIGINT NOT NULL); INSERT INTO \"#dxr_employees\" VALUES(1,1,'Nguyễn',100),(2,1,'B',200),(3,2,'Hidden',1000); INSERT INTO \"#dxr_bonus\" VALUES(1,1,1,10),(2,2,2,9999);").unwrap();
    let (a, b, c) = commands(Dialect::Postgres);
    #[cfg(feature = "syntax")]
    for (command, count) in runtime_commands(Dialect::Postgres) {
        assert_eq!(db.query(&command).unwrap().len(), count);
    }

    let rows = db.query(&a).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["total"], Value::I64(110));
    assert_eq!(db.query(&b).unwrap()[0]["total"], Value::I64(300));
    assert_eq!(db.query(&c).unwrap().len(), 1);
    assert_eq!(PAY.outputs[2].sources.len(), 2);
    assert_eq!(db.sync::<SyncV1>().unwrap().statements.len(), 1);
    let item = SyncV1 {
        id: 1,
        tenant_id: 999,
        name: "Created".into(),
        version: 99,
    };
    let tenant = TenantContext::Field(1.into());
    db.execute(&dx::model_ops::insert(&item, Dialect::Postgres, &tenant).unwrap())
        .unwrap();
    assert_eq!(db.sync::<SyncV2>().unwrap().statements.len(), 2);
    assert!(db.sync::<SyncV2>().unwrap().statements.is_empty());
    let changed = SyncV1 {
        id: 1,
        tenant_id: 999,
        name: "Nguyễn Straße 100%_".into(),
        version: 0,
    };
    let update = dx::model_ops::update(&changed, Dialect::Postgres, &tenant, Some(0)).unwrap();
    assert_eq!(db.execute(&update).unwrap(), 1);
    assert_eq!(db.execute(&update).unwrap(), 0);
    let rollback = db.transaction(|tx| {
        tx.execute(&dx::model_ops::delete(
            &changed,
            Dialect::Postgres,
            &tenant,
        )?)?;
        Err::<(), _>(Error::Conflict)
    });
    assert!(rollback.is_err());
    let command = SYNC_ROWS
        .prepare(
            Dialect::Postgres,
            &[],
            &tenant,
            &Request::default(),
            &AllowAll,
        )
        .unwrap();
    assert_eq!(
        db.query(&command).unwrap()[0]["name"],
        Value::Text("Nguyễn Straße 100%_".into())
    );
    for word in ["NGUYỄN", "STRASSE", "100%_"] {
        let req = Request {
            filter: Some(Filter::Contains {
                field: "name".into(),
                value: word.into(),
            }),
            ..Default::default()
        };
        let command = SYNC_ROWS
            .prepare(Dialect::Postgres, &[], &tenant, &req, &AllowAll)
            .unwrap();
        let rows = db.query(&command).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), 3);
    }
    db.setup_batch("DROP TABLE \"#dxr_sync\"").unwrap();
}
#[test]
#[ignore = "requires explicit local DB test configuration"]
fn mssql_real_database() {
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
    db.setup_batch("CREATE TABLE #dxr_employees(id BIGINT PRIMARY KEY,tenant_id BIGINT NOT NULL,name NVARCHAR(200) NOT NULL,salary BIGINT NOT NULL); CREATE TABLE #dxr_bonus(id BIGINT PRIMARY KEY,tenant_id BIGINT NOT NULL,employee_id BIGINT NOT NULL,amount BIGINT NOT NULL); INSERT INTO #dxr_employees VALUES(1,1,N'Nguyễn',100),(2,1,N'B',200),(3,2,N'Hidden',1000); INSERT INTO #dxr_bonus VALUES(1,1,1,10),(2,2,2,9999);").unwrap();
    let (a, b, c) = commands(Dialect::Mssql);
    #[cfg(feature = "syntax")]
    for (command, count) in runtime_commands(Dialect::Mssql) {
        assert_eq!(db.query(&command).unwrap().len(), count);
    }

    let rows = db.query(&a).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["total"], Value::I64(110));
    assert_eq!(db.query(&b).unwrap()[0]["total"], Value::I64(300));
    assert_eq!(db.query(&c).unwrap().len(), 1);
    assert_eq!(db.sync::<SyncV1>().unwrap().statements.len(), 1);
    let item = SyncV1 {
        id: 1,
        tenant_id: 999,
        name: "Created".into(),
        version: 99,
    };
    let tenant = TenantContext::Field(1.into());
    db.execute(&dx::model_ops::insert(&item, Dialect::Mssql, &tenant).unwrap())
        .unwrap();
    assert_eq!(db.sync::<SyncV2>().unwrap().statements.len(), 2);
    assert!(db.sync::<SyncV2>().unwrap().statements.is_empty());
    let changed = SyncV1 {
        id: 1,
        tenant_id: 999,
        name: "Nguyễn Straße 100%_".into(),
        version: 0,
    };
    let update = dx::model_ops::update(&changed, Dialect::Mssql, &tenant, Some(0)).unwrap();
    assert_eq!(db.execute(&update).unwrap(), 1);
    assert_eq!(db.execute(&update).unwrap(), 0);
    let rollback = db.transaction(|tx| {
        tx.execute(&dx::model_ops::delete(&changed, Dialect::Mssql, &tenant)?)?;
        Err::<(), _>(Error::Conflict)
    });
    assert!(rollback.is_err());
    let command = SYNC_ROWS
        .prepare(Dialect::Mssql, &[], &tenant, &Request::default(), &AllowAll)
        .unwrap();
    assert_eq!(
        db.query(&command).unwrap()[0]["name"],
        Value::Text("Nguyễn Straße 100%_".into())
    );
    for word in ["NGUYỄN", "STRASSE", "100%_"] {
        let req = Request {
            filter: Some(Filter::Contains {
                field: "name".into(),
                value: word.into(),
            }),
            ..Default::default()
        };
        let command = SYNC_ROWS
            .prepare(Dialect::Mssql, &[], &tenant, &req, &AllowAll)
            .unwrap();
        let rows = db.query(&command).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].len(), 3);
    }
}

#[cfg(feature = "syntax")]
fn runtime_commands(d: Dialect) -> Vec<(Command, usize)> {
    use dx::syntax::*;
    let mut catalog = Catalog::new();
    catalog
        .register::<Employee>()
        .unwrap()
        .register::<Bonus>()
        .unwrap();
    let options = CompileOptions::field_tenant("tenant_id");
    let tenant = TenantContext::Field(1.into());
    let grouped=analyze("source(`#dxr_employees` e),fields(e.tenant_id AS tenant,sum(e.salary) AS total),filter(e.salary>0 AND total>{{minimum}})").unwrap().compile("dynamic-group",&catalog,&options).unwrap();
    let boolean = analyze("source(`#dxr_employees` e),fields(e.id),filter(true AND e.salary>150)")
        .unwrap()
        .compile("dynamic-bool", &catalog, &options)
        .unwrap();
    let mut commands = vec![
        (
            grouped
                .prepare(
                    d,
                    &[("minimum", 100.into())],
                    &tenant,
                    &Request::default(),
                    &AllowAll,
                )
                .unwrap(),
            1,
        ),
        (
            boolean
                .prepare(d, &[], &tenant, &Request::default(), &AllowAll)
                .unwrap(),
            1,
        ),
    ];
    for (kind, count) in [("left", 2), ("right", 1), ("full", 2)] {
        let ast=analyze(&format!("source(`#dxr_employees` e,`#dxr_bonus` b,{kind}(b.employee_id=e.id)),fields(e.id,b.amount)")).unwrap();
        let q = ast
            .compile(format!("dynamic-{kind}"), &catalog, &options)
            .unwrap();
        commands.push((
            q.prepare(d, &[], &tenant, &Request::default(), &AllowAll)
                .unwrap(),
            count,
        ));
    }
    commands
}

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
