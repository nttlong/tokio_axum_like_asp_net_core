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

Use the LINQ builder for single-table queries. For column projections, concatenation and casts, see [section 5](#5-repositories-and-multi-tenancy-async). For joins, aggregates, or portable Unicode text search, use the `dx_query!` path described below. LINQ `.contains(...)` uses dialect-specific matching. LINQ partial updates write the specified columns directly, so use `model_ops::update` to change text used by normalized macro queries.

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

## 5. Repositories and multi-tenancy (async)

Most application code does not need the per-engine APIs shown above. The async `Db` facade picks the engine from the connection URL. Repositories give business code one query API that works the same for every tenancy mode and every backend.

If you know Diesel, the query methods below use the same names where Diesel has an equivalent. See the [Diesel comparison](#diesel-comparison) at the end of this section.

### 5.1 Connect

```rust
use dx::Db;

let db = Db::connect("postgres://user:password@localhost:5432/app_db").await?;
```

| URL scheme | Backend |
|---|---|
| `sqlite::memory:`, `sqlite:app.sqlite3` | SQLite |
| `postgres://`, `postgresql://` | PostgreSQL |
| `mssql://`, `sqlserver://` | SQL Server |

Changing the backend means changing only the URL. Business code is unchanged.

### 5.2 Declare models and a repository

A repository is a struct whose fields are `Records<Model>`. `#[derive(DxRepo)]` generates the code that opens every table for one tenant and creates the tables when needed.

```rust
use dx::{DxModel, DxRepo, Records};

#[derive(Debug, Clone, DxModel)]
#[dx(table = "users")]
pub struct User {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(tenant_key, length = 50)]
    pub tenant: String,
    #[dx(length = 50)]
    pub first: String,
    #[dx(length = 50)]
    pub last_name: String,
    pub age: i64,
    #[dx(length = 20)]
    pub department: String,
}

#[derive(DxRepo)]
pub struct AppRepo {
    pub user: Records<User>,
}
```

Diesel declares a table with `table!` and creates it with SQL migrations. In DX the struct is the table definition, and DX creates or extends the table on the first use of each tenant (additive sync only).

### 5.3 Choose a tenancy mode and get a repository

Create one `Tenants` value at startup and share it. Then ask it for a repository per tenant:

```rust
use dx::{Tenancy, Tenants};

let tenants = Tenants::new(db, Tenancy::Schema)?;

let repo = tenants.repo::<AppRepo>("acme").await?;
let user = repo.user.first(|u| u.first.eq("Anna")).await?;
```

| `Tenancy` | Config text | Isolation | Notes |
|---|---|---|---|
| `None` | `none`, `single` | One tenant | The tenant key column is stored as an empty string. |
| `Field` | `field`, `shared` | Shared database and tables, rows separated by the `#[dx(tenant_key)]` column | DX fills the tenant column on insert and adds the tenant filter to every query, update and delete. |
| `Schema` | `schema`, `bridge` | One schema per tenant, named after the tenant | PostgreSQL and SQL Server only. SQLite returns `Error::Unsupported`. |
| `Database` | `database`, `silo` | One database per tenant | Not implemented: `Tenants::new` returns `Error::Unsupported`. |

`Tenancy` implements `FromStr`, so it can be read from configuration: `"bridge".parse::<Tenancy>()?`.

Switching between `None`, `Field` and `Schema` changes only the `Tenancy` value. The query code does not change.

`tenants.repo::<R>(tenant)` returns `Arc<R>`. There is exactly one instance per repository type and tenant. The first call for a tenant creates the schema or tables. When concurrent requests ask for a new tenant at the same time, only one of them runs the setup and the others wait for it and receive the same instance. Call `tenants.forget(tenant)` to drop the cached instances of a tenant.

DX trusts the tenant string. Take it from the authenticated identity, not from user input.

### 5.4 Filter

Write conditions in a closure that receives the model's columns. As in Diesel, comparisons are methods, because Rust's `==` must return `bool` and cannot be translated to SQL.

```rust
let users = repo
    .user
    .filter(|u| {
        u.first.eq("Anna")
            .or(u.first.eq("Bob"))
            .and(u.age.gt(20))
            .and(u.department.is_in(["A", "B"]))
    })
    .to_list()
    .await?;
```

```sql
WHERE ((first = 'Anna' OR first = 'Bob') AND age > 20) AND department IN ('A', 'B')
```

Each `.and(...)` or `.or(...)` wraps everything before it in parentheses, so `a.or(b).and(c)` means `(a OR b) AND c`. Nest the call to group differently: `a.or(b.and(c))`. Several `.filter(...)` calls are combined with `AND`.

| Operation | DX | Diesel |
|---|---|---|
| Equal, not equal | `eq`, `ne` | `eq`, `ne` |
| Greater, greater or equal | `gt`, `gte` | `gt`, `ge` |
| Less, less or equal | `lt`, `lte` | `lt`, `le` |
| In a list | `is_in([..])` | `eq_any([..])` |
| Null checks | `is_null()`, `is_not_null()` | `is_null()`, `is_not_null()` |
| Pattern | `like("a%")` | `like("a%")` |
| Case-insensitive substring | `contains("abc")` | `ilike("%abc%")` (PostgreSQL only) |
| Combine | `and`, `or`, `not` | `and`, `or`, `not(..)` |

`contains` escapes `%`, `_` and `\` and works on every backend.

### 5.5 Order, page, read

```rust
let page = repo
    .user
    .filter(|u| u.age.gte(18))
    .order_by(|u| u.last_name.asc())
    .order_by(|u| u.id.asc())
    .skip(20)
    .take(10)
    .to_list()
    .await?;

let first = repo.user.filter(|u| u.age.gte(18)).first().await?;
let total = repo.user.filter(|u| u.age.gte(18)).count().await?;
let everyone = repo.user.to_list().await?;
```

| DX | Diesel |
|---|---|
| `.order_by(\|u\| u.x.asc())`, called again for each further key | `.order(x.asc())`, then `.then_order_by(..)` |
| `.skip(n)` / `.take(n)` | `.offset(n)` / `.limit(n)` |
| `.to_list().await` | `.load(&mut conn)` |
| `.first().await` returns `Option<M>` | `.first(&mut conn).optional()` |
| `.count().await` | `.count().get_result(&mut conn)` |

### 5.6 Write

```rust
let id = repo.user.insert(&user).await?;
let ids = repo.user.insert_many(&[a, b]).await?;

let changed = repo
    .user
    .update(|u| u.id.eq(id), |u| vec![u.age.set(31), u.department.set("B")])
    .await?;

let removed = repo.user.delete(|u| u.age.lt(18)).await?;
```

| DX | Diesel |
|---|---|
| `repo.user.insert(&row)` | `insert_into(users).values(&row)` |
| `repo.user.update(\|u\| filter, \|u\| vec![u.x.set(v)])` | `update(users.filter(..)).set(x.eq(v))` |
| `repo.user.delete(\|u\| filter)` | `delete(users.filter(..))` |

`insert_many` runs in one transaction. Updates and deletes require a filter and return the number of affected rows. Under `Field` tenancy they only touch the current tenant's rows.

### 5.7 Select columns and expressions

`.select(...)` returns only the chosen columns, like Diesel's `.select(..)`. Pass one column or expression, or a tuple of up to six.

```rust
let names: Vec<String> = repo.user.select(|u| u.first).await?;

let rows: Vec<(i64, String, i64)> = repo
    .user
    .filter(|u| u.age.gt(20))
    .select(|u| (u.id, u.last_name, u.age))
    .await?;
```

### 5.8 Concatenate text (same as Diesel)

`.concat(...)` works as in Diesel. The result can be filtered, ordered and selected, and it is evaluated in SQL.

```rust
let names: Vec<String> = repo
    .user
    .filter(|u| u.first.concat(" ").concat(u.last_name).ilike("%jonny%"))
    .order_by(|u| u.last_name.concat(u.first).asc())
    .select(|u| u.first.concat(" ").concat(u.last_name))
    .await?;
```

`concat` accepts text columns (`String` or `Option<String>`), string literals, `String` values and other text expressions. A `NULL` column counts as an empty string.

Text expressions support `eq`, `ne`, `is_in`, `contains`, `starts_with`, `like`, `ilike`, `asc` and `desc`.

| Backend | `u.first.concat(" ").concat(u.last_name)` |
|---|---|
| PostgreSQL, SQLite | `(COALESCE("first", '') \|\| ' ' \|\| COALESCE("last_name", ''))` |
| SQL Server | `CONCAT([first], N' ', [last_name])` |

### 5.9 Computed columns

To reuse an expression, declare it once on the model. It then behaves like a read-only text column. Diesel has no equivalent; there you would write a helper function that returns the expression.

```rust
#[derive(Debug, Clone, DxModel)]
#[dx(table = "users")]
#[dx(computed(full_name = concat(first, " ", last_name)))]
pub struct User { /* fields as above */ }

let found = repo
    .user
    .filter(|u| u.full_name.contains("jonny"))
    .order_by(|u| u.full_name.asc())
    .select(|u| u.full_name)
    .await?;
```

The macro checks at compile time that every name in `concat(...)` is a `String` field of the model. Computed columns cannot be inserted or updated, and they do not create a database column. `computed(...)` does not support casts yet; use an inline `cast` for number columns.

### 5.10 Cast to text (same as Diesel)

`.cast::<Text>()` works as in Diesel. `.to_text()` is a shorthand for it.

```rust
use dx::sql_types::Text;

let labels: Vec<String> = repo
    .user
    .filter(|u| u.first.concat(" - ").concat(u.age.cast::<Text>()).eq("Bob - 25"))
    .select(|u| u.first.concat(" #").concat(u.age.to_text()))
    .await?;
```

| Backend | `u.age.cast::<Text>()` |
|---|---|
| PostgreSQL, SQLite | `CAST("age" AS TEXT)` |
| SQL Server | `CAST([age] AS NVARCHAR(4000))` |

As in Diesel, only allowed casts compile. Columns of type `i64`, `i32`, `i16`, `i8`, `bool` and `String`, and their `Option<..>` forms, can be cast to `Text`. Casting `Vec<u8>` is a compile error. A `bool` becomes `true`/`false` on PostgreSQL and `1`/`0` on SQLite and SQL Server, so avoid text comparisons on cast booleans.

### 5.11 Limits

- Text expressions are not indexed. A filter on `concat` or `cast` scans the table, which matters for large tables.
- Repositories cover single-table queries. Use `dx_query!` for joins, aggregates and grouped results.

### Diesel comparison

| Task | Diesel | DX |
|---|---|---|
| Table definition | `table!` plus SQL migrations | `#[derive(DxModel)]`, additive sync on first use |
| Filter | `users.filter(name.eq("a"))` | `repo.user.filter(\|u\| u.name.eq("a"))` |
| In a list | `name.eq_any(["a", "b"])` | `u.name.is_in(["a", "b"])` |
| Order | `.order(name.asc())` | `.order_by(\|u\| u.name.asc())` |
| Page | `.offset(20).limit(10)` | `.skip(20).take(10)` |
| Load all | `.load::<User>(&mut conn)` | `.to_list().await` |
| Select columns | `.select((id, name))` | `.select(\|u\| (u.id, u.name))` |
| Concatenate | `first.concat(" ").concat(last)` | `u.first.concat(" ").concat(u.last)` |
| Cast | `age.cast::<Text>()` | `u.age.cast::<Text>()` |
| Insert | `insert_into(users).values(&u)` | `repo.user.insert(&u)` |
| Update | `update(users.filter(..)).set(age.eq(3))` | `repo.user.update(\|u\| .., \|u\| vec![u.age.set(3)])` |
| Delete | `delete(users.filter(..))` | `repo.user.delete(\|u\| ..)` |
| Async | Separate `diesel-async` crate | Built in |
| SQL Server | Not supported | Supported |
| Multi-tenancy | Manual filters or `search_path` | `Tenants` with `Field`, `Schema` or `None` |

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
