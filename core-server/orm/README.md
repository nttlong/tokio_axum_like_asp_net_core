# DX Rust

Build-first ORM implementation, version **0.1.0-alpha.1**. The v1 specification is in [docmentation](docmentation/README.md). This alpha is executable code, but is **not full v1 acceptance**; see [implementation status](IMPLEMENTATION-STATUS.md).

## 1. Set up the project and connect

From the repository root, run:

```powershell
cd rust/orm
cargo run -p dx --example quickstart
```

The workspace declares Rust 1.100. The default `sqlite` feature builds bundled SQLite and needs the platform C build tools. The existing quickstart uses an in-memory database and demonstrates the `dx_query!` API. The complete LINQ example below can be saved as `crates/dx/examples/linq_demo.rs` and run with `cargo run -p dx --example linq_demo`.

For another Rust application in this repository, add `dx` to its `Cargo.toml`. This path assumes the application manifest is one directory below `rust/`. Adjust it relative to your manifest.

```toml
[dependencies]
dx = { path = "../orm/crates/dx" }
```

Use `Database::memory()?` for a temporary SQLite database or `Database::open("employees.sqlite3")?` for a file-backed database. A relative database path is resolved from the process working directory.

## 2. Declare a model and initialize the table

Use `#[derive(DxModel)]` on a struct with named fields. Set `#[dx(table = "...")]` to the physical table name, mark the primary key with `#[dx(primary_key)]`, and add `generated` when the database assigns the key. Each Rust field maps to a same-named column by default. Use `#[dx(column = "column_name")]` for a different physical name and `Option<T>` for a nullable column.

For field-based tenancy, mark a column with `#[dx(tenant_key)]` and pass a `TenantContext::Field` derived from the authenticated tenant. The ORM supplies that value on insert and adds a tenant predicate to the queries in this example. Use `TenantContext::Global` for a model with no tenant key when global access is intentional.

After connecting, call `db.sync::<Employee>(SyncMode::Additive)?` to create the table or apply supported additive changes. `ValidateOnly` checks the schema without applying changes. `Off` skips synchronization. Use a migration for changes such as renames and type changes.

## 3. Insert and query with LINQ-style builders

`DxModel` generates `Employee::query()` and typed columns under `Employee::COL`. Build predicates with methods such as `.eq(...)`, `.gte(...)`, and `.is_null()`. Combine predicates with `.and(...)`, `.or(...)`, or `.not()`. DX binds filter values as SQL parameters.

```rust
use dx::sqlite::{Database, SyncMode};
use dx::{DxModel, TenantContext, Value};

#[derive(Debug, DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
    salary: i64,
    department: Option<String>,
}

fn main() -> dx::Result<()> {
    let mut db = Database::memory()?;
    db.sync::<Employee>(SyncMode::Additive)?;

    let tenant = TenantContext::Field(Value::I64(1));
    let id = db.insert(
        &Employee {
            id: 0,        // DX omits the generated column on insert.
            tenant_id: 0, // The trusted tenant context supplies the stored value.
            name: "Nguyễn Văn An".into(),
            salary: 1_200,
            department: Some("Operations".into()),
        },
        &tenant,
    )?;

    let matching = Employee::query().filter(
        Employee::COL.salary.gte(1_000_i64)
            .and(Employee::COL.department.is_not_null()),
    );
    let page = matching
        .clone()
        .order_by(Employee::COL.salary.desc())
        .order_by(Employee::COL.id.asc())
        .offset(0)
        .limit(10);

    let rows: Vec<Employee> = db.select(&page, &tenant)?;
    let first: Option<Employee> = db.first(&page, &tenant)?;
    let total = db.count(&matching, &tenant)?;

    assert_eq!(total, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(first.map(|employee| employee.id), Some(id));
    println!("Found {total} matching employee(s): {rows:?}");

    let update = Employee::update()
        .set(Employee::COL.salary.set(1_300_i64))
        .filter(Employee::COL.id.eq(id));
    assert_eq!(db.update_where(&update, &tenant)?, 1);

    let by_id = Employee::query().filter(Employee::COL.id.eq(id));
    assert_eq!(db.delete_where(&by_id, &tenant)?, 1);
    assert_eq!(db.count(&by_id, &tenant)?, 0);
    Ok(())
}
```

`select` returns model instances, `first` returns an optional model, and `count` counts the filtered rows before pagination. An explicit order with a unique tie-breaker such as the primary key makes paging deterministic for a fixed set of rows. Updates and deletes return the number of affected rows. Include an explicit filter for the intended rows because the tenant predicate alone can match every row for that tenant.

Use the LINQ builder for single-table queries that return model fields. For joins, aggregates, custom projections, or portable Unicode text search, use the `dx_query!` path described below. LINQ `.contains(...)` uses dialect-specific matching. LINQ partial updates write the specified columns directly, so use `model_ops::update` to change text used by normalized macro queries.

## 4. Connect to PostgreSQL or SQL Server

Enable the optional server adapters in the consuming application's dependency:

```toml
dx = { path = "../orm/crates/dx", features = ["servers"] }
```

The following functions reuse `Employee` from the SQLite example. Supply the environment variables from your local configuration or secrets manager. Run schema synchronization against a development database or as an explicit deployment step with DDL permissions.

### PostgreSQL

```rust
fn postgres_employees() -> Result<Vec<Employee>, Box<dyn std::error::Error>> {
    use dx::servers::Postgres;

    let url = std::env::var("DX_POSTGRES_URL")?;
    let mut db = Postgres::connect(&url)?;
    db.sync::<Employee>()?;

    let tenant = dx::TenantContext::Field(dx::Value::I64(1));
    let query = Employee::query()
        .filter(Employee::COL.salary.gte(1_000_i64))
        .order_by(Employee::COL.id.asc());
    Ok(db.select(&query, &tenant)?)
}
```

`DX_POSTGRES_URL` accepts a URL such as `postgresql://user:password@localhost:5432/app_db`. This adapter currently connects with `NoTls`. PostgreSQL exposes typed `select`, `first`, and `count` helpers.

### SQL Server

```rust
fn mssql_employees()
    -> Result<Vec<std::collections::BTreeMap<String, dx::Value>>, Box<dyn std::error::Error>>
{
    use dx::servers::{Mssql, MssqlAuth, MssqlConfig};

    let mut config = MssqlConfig::new();
    config.host(std::env::var("DX_MSSQL_HOST")?);
    config.port(1433);
    config.database(std::env::var("DX_MSSQL_DATABASE")?);
    config.authentication(MssqlAuth::sql_server(
        std::env::var("DX_MSSQL_USER")?,
        std::env::var("DX_MSSQL_PASSWORD")?,
    ));

    let mut db = Mssql::connect(config)?;
    db.sync::<Employee>()?;

    let tenant = dx::TenantContext::Field(dx::Value::I64(1));
    let command = Employee::query()
        .filter(Employee::COL.salary.gte(1_000_i64))
        .order_by(Employee::COL.id.asc())
        .build_select(dx::Dialect::Mssql, &tenant)?;
    Ok(db.query(&command)?)
}
```

SQL Server runs the LINQ-generated command through `query`, which returns maps keyed by column name. Use `<Employee as dx::FromRow>::from_row(&row)?` to decode a full model row. Configure the server certificate and client trust for your SQL Server environment.

## Workspace checks

Tested toolchain: Rust/Cargo 1.100, Windows MSVC. The workspace declares rust-version 1.100 rather than claiming an older MSRV without testing it. Dependencies are pinned in Cargo.lock. SQLite builds its bundled C library and requires the platform C build tools.

```shell
cargo run -p dx --example quickstart
cargo test --workspace --all-features
cargo test -p dx --all-features --test server_conformance -- --ignored --test-threads=1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Windows helper when Cargo is not on PATH:

```shell
python tools/cargo_task.py run -p dx --example quickstart
```

The helper uses the installed Cargo under the current developer's configured path in this environment; other machines should use Cargo directly or adapt the helper. Do not treat the helper path as a runtime application dependency.

## Architecture

- `dx-core`: model/query descriptors (static or borrowed runtime metadata), typed values, policy checks and bounded output-alias filter/sort renderer. No SQL lexer/parser.
- `dx-compiler`: shared SQL/DSL frontend and AST compiler; used at build time by macros and at runtime only with the optional syntax feature.
- `dx-macros`: `#[derive(DxModel)]` and `dx_query!`. Model columns/types are checked by generated const evaluation at build time. Macro does not connect to a DB.
- `dx`: public API plus SQLite and optional real PostgreSQL/MSSQL adapters.

```rust,ignore
#[derive(DxModel)]
#[dx(table = "employees")]
struct Employee {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key)]
    tenant_id: i64,
    name: String,
}

dx_query!(EMPLOYEES, [Employee],
    "SELECT e.id AS id, e.name AS name FROM employees AS e",
    tenant = "tenant_id", normalize = "name");
```

`EMPLOYEES.sql` contains all three backend SQL templates. `tables`, `access`, `outputs` and output `sources` are generated descriptors. `prepare()` binds values and renders only output-alias filters/sorts; it never parses the base SQL. Table and field policy decisions are supplied by the host; `AllowAll` is an explicit demo/test policy, not a production authorization implementation.

Use `quotes = "[]"` or another supported ASCII quote pair in `dx_query!` for the AST2-style input identifier delimiters. Quoted Unicode/spaces and doubled-close escapes are preserved; dialect output quoting is independent. The handwritten compiler supports a bounded SELECT subset and rejects unsupported/trailing SQL. It is not a claim that all Go grammar has been ported.

## Unicode text search with macro queries

`contains()` is case-insensitive and matches literal substring characters, including `%`, `_` and backslash. Rust applies NFC + full default case folding + NFC. It preserves accents. Declare `normalize = "outputAlias"` for portable contains over a direct source text column. The compiler emits a hidden normalized output; public result mapping excludes it. Computed/grouped/distinct/derived normalized outputs are currently rejected explicitly.

Schema sync creates `__dx_norm_<column>` for model text fields. `model_ops` updates these columns with their original values atomically in one statement. External/raw writers must maintain the same normalization or require an explicit backfill; bypassing the ORM is not a supported guarantee of search coherence. Existing populated text columns lacking normalized counterparts cause MigrationRequired, rather than being silently treated as indexed/ready.

SQLite may additionally use a registered `dx_normalize` scalar function when a query has no normalized projection. Other backends reject that missing capability explicitly. No fallback to lower/ILIKE/collation with different Unicode results is used.

## Schema and model mutation

SQLite exposes explicit `Off`, `ValidateOnly`, `Additive` sync modes with BEGIN IMMEDIATE. Server adapters expose an explicit additive `sync::<M>()`, transaction-scoped schema locks and a plan. Nullable additive fields preserve rows; unsafe additions or incompatible types/nullability return errors. Production index/FK/identity/length diffing and durable migration journaling are not complete; do not advertise this alpha as full schema convergence.

`model_ops::insert/update/delete` generate parameterized backend statements. They force field-tenant values from trusted context; update uses a version predicate when configured and returns affected rows through the driver. The host must treat zero affected rows on a versioned update as conflict. Schema planning and trusted setup are privileged host operations.

## Real database tests

The server tests require explicit invocation with `--ignored` (normal offline tests do not contact servers). They read `DX_TEST_CONFIG`, defaulting locally to `D:/bk/gx/dbtest.txt`. No credentials are embedded or copied into this workspace. The config must contain the existing sqlserver:// and postgresql:// URLs. MSSQL trust-server-certificate is enabled only in the local test fixture; PostgreSQL adapter currently uses NoTls and is not a TLS-ready production driver.

Fixtures use connection-local temporary objects named `#dxr_*`; PostgreSQL sync treats that reserved fixture prefix as TEMP. Tests do not edit existing application/vendor tables. They exercise the same macro-generated joins, field tenancy, bound filters, aggregate type mapping, additive schema sync, model writes, stale version, rollback and Unicode contains on both servers.

For an acceptance run with servers available, use `cargo test --workspace --all-features -- --include-ignored --test-threads=1`; report missing/unavailable servers as a failed gate, not a pass. See the verification report for actual run results and known gaps.

## Schema tenants

Schema routing is implemented for PostgreSQL/MSSQL with a backend-owned `TenantRegistry`, resolved `TenantContext::Schema` and a tenant-bound `db.tenant(&context)?` session. Query fragments qualify every physical source without changing connection state or parsing SQL at runtime. Session CRUD and additive `sync::<M>()` use the same schema; commands belonging to another tenant/dialect and unscoped raw commands are rejected.

See [schema tenancy usage and boundaries](docmentation/Schema-Multitenancy.md). Run `cargo run -p dx --example schema_routing` to inspect both dialects without a DB. Artifact version is now 2; rebuild macros/query descriptors. SQLite explicitly rejects schema mode. Database registry/pool binding remains outstanding.

## Optional runtime AST / Go-style DSL

Enable `syntax` for `dx::syntax::analyze`, typed Catalog compilation and reusable owned runtime plans. Macro queries remain build-first. See [Runtime Syntax and Go parity](docmentation/Runtime-Syntax.md). Run `cargo run -p dx --features syntax --example runtime_syntax` for an executable SQLite sample.
