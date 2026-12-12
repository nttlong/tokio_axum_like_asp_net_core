use dx::*;

#[derive(DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key)]
    id: i64,
    name: String,
}
dx_query!(
    EMPLOYEES,
    [Employee],
    "SELECT e.id AS id,e.name AS name FROM employees AS e",
    normalize = "name"
);

fn main() -> Result<()> {
    let mut registry = TenantRegistry::new();
    registry.register_schema("customer-a", "tenant_customer_a")?;
    registry.register_schema("customer-b", "tenant_customer_b")?;
    let context = registry.resolve("customer-a")?;
    for d in [Dialect::Mssql, Dialect::Postgres] {
        let command = EMPLOYEES.prepare(d, &[], &context, &Request::default(), &AllowAll)?;
        println!("{d:?}: {}", command.sql());
    }
    Ok(())
}
