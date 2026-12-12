use dx::sqlite::{Database, SyncMode};
use dx::{
    AllowAll, DataType, Direction, DxModel, Filter, Request, Sort, TenantContext, Value, dx_query,
};

#[derive(Debug, DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    salary: i64,
}

// SQL and physical-source metadata for all three backends are generated at build time.
dx_query!(
    EMPLOYEES,
    [Employee],
    "SELECT e.id AS id,e.name AS name,e.salary AS salary FROM employees AS e",
    tenant = "tenant_id",
    normalize = "name"
);

fn main() -> dx::Result<()> {
    let mut db = Database::memory()?;
    db.sync::<Employee>(SyncMode::Additive)?;
    let tenant = TenantContext::Field(Value::I64(1));
    db.insert(
        &Employee {
            id: 0,
            tenant_id: 0,
            name: "Nguyễn Văn An".into(),
            salary: 100,
        },
        &tenant,
    )?;
    let request = Request {
        filter: Some(Filter::Contains {
            field: "name".into(),
            value: "NGUYỄN".into(),
        }),
        sort: vec![Sort {
            field: "id".into(),
            direction: Direction::Asc,
        }],
        ..Default::default()
    };
    let command = EMPLOYEES.prepare(dx::Dialect::Sqlite, &[], &tenant, &request, &AllowAll)?;
    assert_eq!(EMPLOYEES.outputs[1].ty, DataType::Text);
    println!(
        "query={} fingerprint={:016x}",
        command.query_id(),
        EMPLOYEES.fingerprint
    );
    println!("tables={:?}", EMPLOYEES.tables);
    println!("name lineage={:?}", EMPLOYEES.outputs[1].sources);
    for row in db.query(&command)? {
        println!("{row:?}");
    }
    Ok(())
}
