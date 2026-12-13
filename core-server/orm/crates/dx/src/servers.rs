//! Synchronous host adapters for real PostgreSQL and MSSQL execution.
//! Connections are explicit and owned by the caller; pooling is not yet implemented.
use crate::*;
use std::collections::BTreeMap;

struct PgCitext(String);
impl<'a> postgres::types::FromSql<'a> for PgCitext {
    fn from_sql(
        _ty: &postgres::types::Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(std::str::from_utf8(raw)?.to_string()))
    }
    fn accepts(ty: &postgres::types::Type) -> bool {
        ty.name() == "citext"
    }
}
impl postgres::types::ToSql for PgCitext {
    fn to_sql(
        &self,
        _ty: &postgres::types::Type,
        out: &mut postgres::types::private::BytesMut,
    ) -> std::result::Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(postgres::types::IsNull::No)
    }
    fn accepts(ty: &postgres::types::Type) -> bool {
        ty.name() == "citext"
            || *ty == postgres::types::Type::TEXT
            || *ty == postgres::types::Type::VARCHAR
    }
    postgres::types::to_sql_checked!();
}
impl std::fmt::Debug for PgCitext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PgCitext").field(&self.0).finish()
    }
}

fn parse_iso_to_system_time(s: &str) -> std::time::SystemTime {
    let bytes = s.as_bytes();
    if bytes.len() >= 19 && (bytes[10] == b'T' || bytes[10] == b' ') {
        let parse_u = |a: usize, b: usize| s.get(a..b).and_then(|v| v.parse::<i64>().ok());
        if let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (
            parse_u(0, 4),
            parse_u(5, 7),
            parse_u(8, 10),
            parse_u(11, 13),
            parse_u(14, 16),
            parse_u(17, 19),
        ) {
            let y_adj = if mo <= 2 { y - 1 } else { y };
            let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
            let yoe = y_adj - era * 400;
            let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
            let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
            let days = era * 146097 + doe - 719468;
            let secs = days * 86400 + h * 3600 + mi * 60 + se;
            if secs >= 0 {
                return std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
            }
        }
    }
    std::time::SystemTime::now()
}

fn bind_pg_values(
    values: &[Value],
    param_types: &[postgres::types::Type],
) -> Vec<Box<dyn postgres::types::ToSql + Sync>> {
    use postgres::types::{ToSql, Type};
    values
        .iter()
        .enumerate()
        .map(|(i, v)| -> Box<dyn ToSql + Sync> {
            let ty = param_types.get(i);
            match v {
                Value::Null => match ty {
                    Some(&Type::BOOL) => Box::new(None::<bool>),
                    Some(&Type::INT2) => Box::new(None::<i16>),
                    Some(&Type::INT4) => Box::new(None::<i32>),
                    Some(&Type::INT8) => Box::new(None::<i64>),
                    Some(&Type::FLOAT4) => Box::new(None::<f32>),
                    Some(&Type::FLOAT8) => Box::new(None::<f64>),
                    Some(&Type::BYTEA) => Box::new(None::<Vec<u8>>),
                    Some(&Type::TIMESTAMPTZ) | Some(&Type::TIMESTAMP) => {
                        Box::new(None::<std::time::SystemTime>)
                    }
                    Some(t) if t.name() == "citext" => Box::new(None::<PgCitext>),
                    _ => Box::new(None::<String>),
                },
                Value::Bool(b) => Box::new(*b),
                Value::I64(n) => match ty {
                    Some(&Type::INT2) => Box::new(*n as i16),
                    Some(&Type::INT4) => Box::new(*n as i32),
                    Some(&Type::FLOAT4) => Box::new(*n as f32),
                    Some(&Type::FLOAT8) => Box::new(*n as f64),
                    _ => Box::new(*n),
                },
                Value::Text(s) => match ty {
                    Some(&Type::FLOAT8) => Box::new(s.trim().parse::<f64>().unwrap_or(0.0)),
                    Some(&Type::FLOAT4) => Box::new(s.trim().parse::<f32>().unwrap_or(0.0)),
                    Some(&Type::INT4) => Box::new(s.trim().parse::<i32>().unwrap_or(0)),
                    Some(&Type::INT8) => Box::new(s.trim().parse::<i64>().unwrap_or(0)),
                    Some(&Type::TIMESTAMPTZ) | Some(&Type::TIMESTAMP) => {
                        Box::new(parse_iso_to_system_time(s))
                    }
                    Some(t) if t.name() == "citext" => Box::new(PgCitext(s.clone())),
                    _ => Box::new(s.clone()),
                },
                Value::Bytes(b) => Box::new(b.clone()),
            }
        })
        .collect()
}

fn pg_err(e: postgres::Error) -> Error {
    if let Some(db) = e.as_db_error() {
        return Error::db(DbError::from_postgres(
            db.code().code(),
            db.message(),
            db.detail(),
            db.table(),
            db.column(),
            db.constraint(),
        ));
    }
    let mut err = DbError::new(DbErrorType::System, e.to_string());
    err.dialect = Some(Dialect::Postgres);
    Error::db(err)
}

pub struct Postgres {
    client: postgres::Client,
    in_transaction: bool,
    citext_ready: bool,
}
impl Postgres {
    pub fn connect(url: &str) -> Result<Self> {
        postgres::Client::connect(url, postgres::NoTls)
            .map(|client| Self {
                client,
                in_transaction: false,
                citext_ready: false,
            })
            .map_err(|_| Error::Database("PostgreSQL connection failed (URL redacted)".into()))
    }
    /// Checks `pg_extension` for `citext` and automatically runs
    /// `CREATE EXTENSION IF NOT EXISTS citext;` if it is not yet installed.
    pub fn ensure_citext_extension(&mut self) -> Result<()> {
        if self.citext_ready {
            return Ok(());
        }
        let rows = self
            .client
            .query("SELECT 1 FROM pg_extension WHERE extname = 'citext'", &[])
            .map_err(pg_err)?;
        if rows.is_empty() {
            self.client
                .batch_execute("CREATE EXTENSION IF NOT EXISTS citext;")
                .map_err(pg_err)?;
        }
        self.citext_ready = true;
        Ok(())
    }
    pub fn setup_batch(&mut self, sql: &str) -> Result<()> {
        self.client.batch_execute(sql).map_err(pg_err)
    }
    pub fn execute(&mut self, cmd: &Command) -> Result<u64> {
        use postgres::types::ToSql;
        let stmt = self.client.prepare(cmd.sql()).map_err(pg_err)?;
        let owned = bind_pg_values(cmd.values(), stmt.params());
        let params = owned
            .iter()
            .map(|b| b.as_ref() as &(dyn ToSql + Sync))
            .collect::<Vec<_>>();
        self.client.execute(&stmt, &params).map_err(pg_err)
    }
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.in_transaction {
            return Err(Error::Unsupported(
                "nested transaction/sync is not supported".into(),
            ));
        }
        self.setup_batch("BEGIN")?;
        self.in_transaction = true;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        self.in_transaction = false;
        match result {
            Ok(Ok(v)) => {
                self.setup_batch("COMMIT")?;
                Ok(v)
            }
            Ok(Err(e)) => {
                let _ = self.setup_batch("ROLLBACK");
                Err(e)
            }
            Err(p) => {
                let _ = self.setup_batch("ROLLBACK");
                std::panic::resume_unwind(p)
            }
        }
    }
    pub fn sync<M: Model>(&mut self) -> Result<crate::schema::Plan> {
        self.sync_in::<M>(&TenantContext::Global)
    }
    /// Provision and sync only the registry-selected schema in one transaction.
    pub fn sync_in<M: Model>(&mut self, tenant: &TenantContext) -> Result<crate::schema::Plan> {
        self.ensure_citext_extension()?;
        let d = Dialect::Postgres;
        let table = tenant_table(d, M::META.table, tenant)?;
        let schema = schema_name(tenant, d)?.map(str::to_owned);
        self.transaction(|db| {
            if let Some(schema) = &schema {
                let resource = format!("dx.schema.{schema}");
                db.client.query("SELECT pg_advisory_xact_lock(hashtext($1))", &[&resource])
                    .map_err(|e| Error::Database(e.to_string()))?;
                db.setup_batch(&format!("CREATE SCHEMA IF NOT EXISTS {}", d.quote(schema)))?;
            }
            let resource = format!("dx.sync.{table}");
            db.client.query("SELECT pg_advisory_xact_lock(hashtext($1))", &[&resource])
                .map_err(|e| Error::Database(e.to_string()))?;
            let rows = db.query(&Command::trusted_setup(
                "SELECT a.attname::text AS name,t.typname::text AS data_type,NOT a.attnotnull AS nullable FROM pg_attribute a JOIN pg_type t ON t.oid=a.atttypid WHERE a.attrelid=to_regclass($1) AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum".into(),
                vec![Value::Text(table.clone())],
            ))?;
            let live = decode_columns(&rows)?;
            let has_rows = if live.is_empty() { false } else {
                db.query(&Command::trusted_setup(format!("SELECT COUNT(*) AS count FROM {table}"), vec![]))?[0]["count"] != Value::I64(0)
            };
            let mut plan = crate::schema::plan_in(&M::META, d, if live.is_empty() {None} else {Some(&live)}, has_rows, tenant)?;
            let live_indexes = if live.is_empty() { Vec::new() } else {
                let rows = db.query(&Command::trusted_setup(
                    "SELECT i.relname::text AS name,ix.indisunique AS is_unique,a.attname::text AS column_name FROM pg_index ix JOIN pg_class i ON i.oid=ix.indexrelid CROSS JOIN LATERAL unnest(ix.indkey::int2[]) WITH ORDINALITY AS k(attnum,ord) JOIN pg_attribute a ON a.attrelid=ix.indrelid AND a.attnum=k.attnum WHERE ix.indrelid=to_regclass($1) ORDER BY i.relname,k.ord".into(),
                    vec![Value::Text(table.clone())],
                ))?;
                decode_indexes(&rows)?
            };
            plan.statements.extend(crate::schema::plan_indexes(&M::META, d, tenant, &live_indexes)?);
            for statement in &plan.statements { db.setup_batch(statement)?; }
            Ok(plan)
        })
    }
    pub fn query(&mut self, cmd: &Command) -> Result<Vec<BTreeMap<String, Value>>> {
        use postgres::types::{ToSql, Type};
        let stmt = self.client.prepare(cmd.sql()).map_err(pg_err)?;
        let owned = bind_pg_values(cmd.values(), stmt.params());
        let params = owned
            .iter()
            .map(|b| b.as_ref() as &(dyn ToSql + Sync))
            .collect::<Vec<_>>();
        let rows = self.client.query(&stmt, &params).map_err(pg_err)?;
        let mut result = Vec::new();
        for row in rows {
            let mut out = BTreeMap::new();
            for (i, c) in row.columns().iter().enumerate() {
                let v = match *c.type_() {
                    Type::INT8 => row
                        .try_get::<_, Option<i64>>(i)
                        .map(|v| v.map(Value::I64).unwrap_or(Value::Null)),
                    Type::INT4 => row
                        .try_get::<_, Option<i32>>(i)
                        .map(|v| v.map(|i| Value::I64(i as i64)).unwrap_or(Value::Null)),
                    Type::INT2 => row
                        .try_get::<_, Option<i16>>(i)
                        .map(|v| v.map(|i| Value::I64(i as i64)).unwrap_or(Value::Null)),
                    Type::BOOL => row
                        .try_get::<_, Option<bool>>(i)
                        .map(|v| v.map(Value::Bool).unwrap_or(Value::Null)),
                    Type::TEXT | Type::VARCHAR | Type::BPCHAR => row
                        .try_get::<_, Option<String>>(i)
                        .map(|v| v.map(Value::Text).unwrap_or(Value::Null)),
                    _ if c.type_().name() == "citext" => row
                        .try_get::<_, Option<PgCitext>>(i)
                        .map(|v| v.map(|t| Value::Text(t.0)).unwrap_or(Value::Null)),
                    Type::BYTEA => row
                        .try_get::<_, Option<Vec<u8>>>(i)
                        .map(|v| v.map(Value::Bytes).unwrap_or(Value::Null)),
                    Type::FLOAT8 => row
                        .try_get::<_, Option<f64>>(i)
                        .map(|v| v.map(|f| Value::Text(f.to_string())).unwrap_or(Value::Null)),
                    Type::FLOAT4 => row
                        .try_get::<_, Option<f32>>(i)
                        .map(|v| v.map(|f| Value::Text(f.to_string())).unwrap_or(Value::Null)),
                    Type::TIMESTAMPTZ | Type::TIMESTAMP => row
                        .try_get::<_, Option<std::time::SystemTime>>(i)
                        .map(|v| {
                            v.map(|st| {
                                let secs = st
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_secs())
                                    .unwrap_or(0);
                                Value::Text(format!("unix:{secs}"))
                            })
                            .unwrap_or(Value::Null)
                        }),
                    _ => {
                        return Err(Error::Unsupported(format!(
                            "PostgreSQL result type {}",
                            c.type_()
                        )));
                    }
                }
                .map_err(|e| Error::Database(e.to_string()))?;
                out.insert(c.name().into(), v);
            }
            result.push(out);
        }
        Ok(result)
    }
    pub fn insert<M: Record>(&mut self, item: &M, tenant: &TenantContext) -> Result<i64> {
        let command = crate::model_ops::insert(item, Dialect::Postgres, tenant)?;
        let generated = M::META.columns.iter().any(|c| c.generated);
        if generated {
            let rows = self
                .query(&command)
                .map_err(|e| e.enrich_with_model(&M::META))?;
            crate::notify_mutation(crate::MutationOp::Insert, &M::META);
            if let Some(row) = rows.first() {
                if let Some(Value::I64(id)) = row.values().next() {
                    return Ok(*id);
                }
            }
            return Ok(0);
        }
        self.execute(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        crate::notify_mutation(crate::MutationOp::Insert, &M::META);
        Ok(0)
    }
    pub fn select<M: FromRow>(
        &mut self,
        q: &QueryBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<Vec<M>> {
        let cmd = q.build_select(Dialect::Postgres, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.iter().map(M::from_row).collect()
    }
    pub fn first<M: FromRow>(
        &mut self,
        q: &QueryBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<Option<M>> {
        let cmd = q.clone().limit(1).build_select(Dialect::Postgres, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.first().map(M::from_row).transpose()
    }
    pub fn count<M: Model>(&mut self, q: &QueryBuilder<M>, tenant: &TenantContext) -> Result<u64> {
        let cmd = q.build_count(Dialect::Postgres, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        match rows.first().and_then(|r| r.get("cnt")) {
            Some(Value::I64(n)) => Ok(*n as u64),
            _ => Ok(0),
        }
    }
    pub fn delete_where<M: Model>(
        &mut self,
        q: &QueryBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<u64> {
        let cmd = q.build_delete(Dialect::Postgres, tenant)?;
        let n = self
            .execute(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(crate::MutationOp::Delete, &M::META);
        }
        Ok(n)
    }
    pub fn update_where<M: Model>(
        &mut self,
        u: &UpdateBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<u64> {
        let cmd = u.build(Dialect::Postgres, tenant)?;
        let n = self
            .execute(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(crate::MutationOp::Update, &M::META);
        }
        Ok(n)
    }
}

fn mssql_err(e: tiberius::error::Error) -> Error {
    if let tiberius::error::Error::Server(token) = &e {
        return Error::db(DbError::from_mssql(token.code(), token.message()));
    }
    let mut err = DbError::new(DbErrorType::System, e.to_string());
    err.dialect = Some(Dialect::Mssql);
    Error::db(err)
}

type Client = tiberius::Client<tokio_util::compat::Compat<tokio::net::TcpStream>>;
pub struct Mssql {
    runtime: tokio::runtime::Runtime,
    client: Client,
    in_transaction: bool,
}
impl Mssql {
    pub fn connect(config: tiberius::Config) -> Result<Self> {
        use tokio_util::compat::TokioAsyncWriteCompatExt;
        let runtime = tokio::runtime::Runtime::new()
            .map_err(|_| Error::Database("cannot start MSSQL adapter runtime".into()))?;
        let client = runtime.block_on(async {
            let stream = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                tokio::net::TcpStream::connect(config.get_addr()),
            )
            .await
            .map_err(|_| Error::Database("MSSQL connect timeout".into()))?
            .map_err(|_| Error::Database("MSSQL transport failed".into()))?;
            stream
                .set_nodelay(true)
                .map_err(|_| Error::Database("MSSQL transport setup failed".into()))?;
            Client::connect(config, stream.compat_write())
                .await
                .map_err(|_| Error::Database("MSSQL login failed (credentials redacted)".into()))
        })?;
        Ok(Self {
            runtime,
            client,
            in_transaction: false,
        })
    }
    pub fn setup_batch(&mut self, sql: &str) -> Result<()> {
        self.runtime.block_on(async {
            self.client
                .simple_query(sql)
                .await
                .map_err(mssql_err)?
                .into_results()
                .await
                .map_err(mssql_err)?;
            Ok(())
        })
    }
    pub fn execute(&mut self, cmd: &Command) -> Result<u64> {
        self.runtime.block_on(async {
            let mut q = tiberius::Query::new(cmd.sql());
            for v in cmd.values() {
                match v {
                    Value::Null => q.bind(None::<&str>),
                    Value::I64(i) => q.bind(*i),
                    Value::Bool(b) => q.bind(*b),
                    Value::Text(s) => q.bind(s.as_str()),
                    Value::Bytes(b) => q.bind(b.as_slice()),
                }
            }
            q.execute(&mut self.client)
                .await
                .map(|r| r.total())
                .map_err(mssql_err)
        })
    }
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.in_transaction {
            return Err(Error::Unsupported(
                "nested transaction/sync is not supported".into(),
            ));
        }
        self.setup_batch("BEGIN TRANSACTION")?;
        self.in_transaction = true;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        self.in_transaction = false;
        match result {
            Ok(Ok(v)) => {
                self.setup_batch("COMMIT")?;
                Ok(v)
            }
            Ok(Err(e)) => {
                let _ = self.setup_batch("ROLLBACK");
                Err(e)
            }
            Err(p) => {
                let _ = self.setup_batch("ROLLBACK");
                std::panic::resume_unwind(p)
            }
        }
    }
    pub fn sync<M: Model>(&mut self) -> Result<crate::schema::Plan> {
        self.sync_in::<M>(&TenantContext::Global)
    }
    pub fn sync_in<M: Model>(&mut self, tenant: &TenantContext) -> Result<crate::schema::Plan> {
        let d = Dialect::Mssql;
        let table = tenant_table(d, M::META.table, tenant)?;
        let schema = schema_name(tenant, d)?.map(str::to_owned);
        self.transaction(|db| {
            if let Some(schema) = &schema {
                db.schema_lock(&format!("dx.schema.{schema}"))?;
                db.setup_batch(&format!("IF SCHEMA_ID(N'{schema}') IS NULL EXEC(N'CREATE SCHEMA {}');", d.quote(schema)))?;
            }
            db.schema_lock(&format!("dx.sync.{table}"))?;
            let (catalog, object) = if M::META.table.starts_with('#') {
                ("tempdb.sys.columns", format!("tempdb..{}", M::META.table))
            } else { ("sys.columns", table.clone()) };
            let rows = db.query(&Command::trusted_setup(
                format!("SELECT name AS name,TYPE_NAME(system_type_id) AS data_type,is_nullable AS nullable FROM {catalog} WHERE object_id=OBJECT_ID(@P1) ORDER BY column_id"),
                vec![Value::Text(object)],
            ))?;
            let live = decode_columns(&rows)?;
            let has_rows = if live.is_empty() { false } else {
                db.query(&Command::trusted_setup(format!("SELECT COUNT_BIG(*) AS count FROM {table}"), vec![]))?[0]["count"] != Value::I64(0)
            };
            let mut plan = crate::schema::plan_in(&M::META, d, if live.is_empty() {None} else {Some(&live)}, has_rows, tenant)?;
            let live_indexes = if live.is_empty() { Vec::new() } else {
                let (indexes, index_columns, columns) = if M::META.table.starts_with('#') {
                    ("tempdb.sys.indexes", "tempdb.sys.index_columns", "tempdb.sys.columns")
                } else { ("sys.indexes", "sys.index_columns", "sys.columns") };
                let object = if M::META.table.starts_with('#') { format!("tempdb..{}", M::META.table) } else { table.clone() };
                let rows = db.query(&Command::trusted_setup(
                    format!("SELECT i.name AS name,i.is_unique AS is_unique,c.name AS column_name FROM {indexes} i JOIN {index_columns} ic ON ic.object_id=i.object_id AND ic.index_id=i.index_id JOIN {columns} c ON c.object_id=ic.object_id AND c.column_id=ic.column_id WHERE i.object_id=OBJECT_ID(@P1) AND ic.key_ordinal>0 ORDER BY i.name,ic.key_ordinal"),
                    vec![Value::Text(object)],
                ))?;
                decode_indexes(&rows)?
            };
            plan.statements.extend(crate::schema::plan_indexes(&M::META, d, tenant, &live_indexes)?);
            for statement in &plan.statements { db.setup_batch(statement)?; }
            Ok(plan)
        })
    }
    fn schema_lock(&mut self, resource: &str) -> Result<()> {
        let resource = resource.replace('\'', "''");
        self.setup_batch(&format!("DECLARE @r INT; EXEC @r=sp_getapplock @Resource=N'{resource}',@LockMode='Exclusive',@LockOwner='Transaction',@LockTimeout=10000; IF @r<0 THROW 50001,'DX schema lock timeout',1;"))
    }
    pub fn query(&mut self, cmd: &Command) -> Result<Vec<BTreeMap<String, Value>>> {
        self.runtime.block_on(async {
            let mut q = tiberius::Query::new(cmd.sql());
            for v in cmd.values() {
                match v {
                    Value::Null => q.bind(None::<&str>),
                    Value::I64(i) => q.bind(*i),
                    Value::Bool(b) => q.bind(*b),
                    Value::Text(s) => q.bind(s.as_str()),
                    Value::Bytes(b) => q.bind(b.as_slice()),
                }
            }
            let rows = q
                .query(&mut self.client)
                .await
                .map_err(|e| Error::Database(e.to_string()))?
                .into_first_result()
                .await
                .map_err(|e| Error::Database(e.to_string()))?;
            let mut result = Vec::new();
            for row in rows {
                let mut out = BTreeMap::new();
                for (i, (c, v)) in row
                    .columns()
                    .iter()
                    .zip(row.cells().map(|(_, v)| v))
                    .enumerate()
                {
                    let value = match v {
                        tiberius::ColumnData::I64(v) => v.map(Value::I64).unwrap_or(Value::Null),
                        tiberius::ColumnData::I32(v) => {
                            v.map(|i| Value::I64(i as i64)).unwrap_or(Value::Null)
                        }
                        tiberius::ColumnData::I16(v) => {
                            v.map(|i| Value::I64(i as i64)).unwrap_or(Value::Null)
                        }
                        tiberius::ColumnData::U8(v) => {
                            v.map(|i| Value::I64(i as i64)).unwrap_or(Value::Null)
                        }
                        tiberius::ColumnData::Bit(v) => v.map(Value::Bool).unwrap_or(Value::Null),
                        tiberius::ColumnData::String(v) => v
                            .as_ref()
                            .map(|s| Value::Text(s.to_string()))
                            .unwrap_or(Value::Null),
                        tiberius::ColumnData::Binary(v) => v
                            .as_ref()
                            .map(|b| Value::Bytes(b.to_vec()))
                            .unwrap_or(Value::Null),
                        _ => {
                            return Err(Error::Unsupported(format!(
                                "MSSQL result codec at column {i}"
                            )));
                        }
                    };
                    out.insert(c.name().into(), value);
                }
                result.push(out);
            }
            Ok(result)
        })
    }
}
pub use tiberius::{AuthMethod as MssqlAuth, Config as MssqlConfig};
fn decode_columns(rows: &[BTreeMap<String, Value>]) -> Result<Vec<crate::schema::LiveColumn>> {
    rows.iter()
        .map(|r| {
            let name = if let Value::Text(s) = &r["name"] {
                s.clone()
            } else {
                return Err(Error::Validation("invalid schema name".into()));
            };
            let ty = match &r["data_type"] {
                Value::Text(s) => match s.to_lowercase().as_str() {
                    "bigint" | "int8" | "int4" | "int2" | "integer" => DataType::I64,
                    "bit" | "bool" => DataType::Bool,
                    "text" | "citext" | "varchar" | "nvarchar" | "bpchar" | "float8"
                    | "float4" | "timestamptz" | "timestamp" => DataType::Text,
                    "bytea" | "varbinary" => DataType::Bytes,
                    _ => return Err(Error::Migration(format!("unsupported live type {s}"))),
                },
                _ => return Err(Error::Validation("invalid schema type".into())),
            };
            let nullable = match r["nullable"] {
                Value::Bool(v) => v,
                Value::I64(v) => v != 0,
                _ => return Err(Error::Validation("invalid nullable metadata".into())),
            };
            Ok(crate::schema::LiveColumn { name, ty, nullable })
        })
        .collect()
}
fn decode_indexes(rows: &[BTreeMap<String, Value>]) -> Result<Vec<crate::schema::LiveIndex>> {
    let text = |r: &BTreeMap<String, Value>, key: &str| match r.get(key) {
        Some(Value::Text(s)) => Ok(s.clone()),
        _ => Err(Error::Validation(format!("invalid index metadata {key}"))),
    };
    let mut flat = Vec::with_capacity(rows.len());
    for r in rows {
        let unique = match r.get("is_unique") {
            Some(Value::Bool(v)) => *v,
            Some(Value::I64(v)) => *v != 0,
            _ => return Err(Error::Validation("invalid index metadata is_unique".into())),
        };
        flat.push((text(r, "name")?, unique, text(r, "column_name")?));
    }
    Ok(crate::schema::collect_indexes(flat))
}
