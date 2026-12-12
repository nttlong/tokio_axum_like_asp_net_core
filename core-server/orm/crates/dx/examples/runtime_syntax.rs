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
    salary: i64,
}
fn main() -> dx::Result<()> {
    let mut db = dx::sqlite::Database::memory()?;
    db.sync::<Employee>(dx::sqlite::SyncMode::Additive)?;
    let tenant = TenantContext::Field(1.into());
    db.insert(
        &Employee {
            id: 1,
            tenant_id: 999,
            name: "Nguyễn An".into(),
            salary: 200,
        },
        &tenant,
    )?;
    let mut catalog = Catalog::new();
    catalog.register::<Employee>()?;
    let ast =
        analyze("source(employees e),fields(e.id,e.name,e.salary AS pay),filter(pay>{{minimum}})")?;
    let plan = ast.compile(
        "runtime-example",
        &catalog,
        &CompileOptions::field_tenant("tenant_id"),
    )?;
    let command = plan.prepare(
        Dialect::Sqlite,
        &[("minimum", 150.into())],
        &tenant,
        &Request::default(),
        &AllowAll,
    )?;
    println!(
        "tables={:?}; output={:?}",
        plan.tables(),
        plan.output_fields()
    );
    println!("rows={:?}", db.query(&command)?);
    Ok(())
}
