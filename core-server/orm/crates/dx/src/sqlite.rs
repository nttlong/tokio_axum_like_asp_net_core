//! SQLite execution, additive synchronization and tenant-enforced CRUD.
use crate::*;
use rusqlite::{
    Connection,
    functions::FunctionFlags,
    params_from_iter,
    types::{Value as SqlValue, ValueRef},
};
use std::collections::BTreeMap;

pub struct Database {
    conn: Connection,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    Off,
    ValidateOnly,
    Additive,
}
#[derive(Debug)]
pub struct SyncPlan {
    pub statements: Vec<String>,
}
fn err(e: rusqlite::Error) -> Error {
    match &e {
        rusqlite::Error::SqliteFailure(ffi, msg) => {
            let text = msg
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| e.to_string());
            Error::db(DbError::from_sqlite(Some(ffi.extended_code), &text))
        }
        _ => Error::db(DbError::from_sqlite(None, &e.to_string())),
    }
}
fn sql_value(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::I64(i) => SqlValue::Integer(*i),
        Value::Text(s) => SqlValue::Text(s.clone()),
        Value::Bytes(b) => SqlValue::Blob(b.clone()),
    }
}
impl Database {
    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(err)?)
    }
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::init(Connection::open(path).map_err(err)?)
    }
    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
            .map_err(err)?;
        conn.create_scalar_function(
            "dx_normalize",
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                let s = ctx.get::<Option<String>>(0)?;
                Ok(s.map(|s| normalize(&s)))
            },
        )
        .map_err(err)?;
        Ok(Self { conn })
    }
    /// Explicit trusted setup/fixture SQL, not a tenant-safe application query API.
    pub fn setup_batch(&self, sql: &str) -> Result<()> {
        self.conn.execute_batch(sql).map_err(err)
    }
    pub fn execute(&self, cmd: &Command) -> Result<u64> {
        self.conn
            .execute(
                cmd.sql(),
                params_from_iter(cmd.values().iter().map(sql_value)),
            )
            .map(|n| n as u64)
            .map_err(err)
    }
    pub fn query(&self, command: &Command) -> Result<Vec<BTreeMap<String, Value>>> {
        let mut stmt = self.conn.prepare(command.sql()).map_err(err)?;
        let names = stmt.column_names().map(String::from).collect::<Vec<_>>();
        let values = command.values().iter().map(sql_value).collect::<Vec<_>>();
        let mut rows = stmt.query(params_from_iter(values)).map_err(err)?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().map_err(err)? {
            let mut out = BTreeMap::new();
            for (i, name) in names.iter().enumerate() {
                let value = match row.get_ref(i).map_err(err)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(i) => Value::I64(i),
                    ValueRef::Text(s) => Value::Text(
                        std::str::from_utf8(s)
                            .map_err(|_| Error::Validation("invalid UTF8".into()))?
                            .into(),
                    ),
                    ValueRef::Blob(b) => Value::Bytes(b.to_vec()),
                    ValueRef::Real(_) => {
                        return Err(Error::Unsupported("floating point result codec".into()));
                    }
                };
                out.insert(name.clone(), value);
            }
            result.push(out);
        }
        Ok(result)
    }
    pub fn plan<M: Model>(&self) -> Result<SyncPlan> {
        let m = &M::META;
        let q = Dialect::Sqlite;
        let exists: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [m.table],
                |r| r.get(0),
            )
            .map_err(err)?;
        let definition = |c: &Column, creating: bool| -> Result<String> {
            let mut s = format!(
                "{} {}",
                q.quote(c.name),
                match c.ty {
                    DataType::I64 | DataType::Bool => "INTEGER",
                    DataType::Text => "TEXT",
                    DataType::Bytes => "BLOB",
                }
            );
            if creating && c.primary && m.columns.iter().filter(|c| c.primary).count() == 1 {
                s.push_str(" PRIMARY KEY");
                if c.generated {
                    s.push_str(" AUTOINCREMENT");
                }
            }
            if !c.nullable {
                s.push_str(" NOT NULL");
            }
            Ok(s)
        };
        if !exists {
            let mut defs = m
                .columns
                .iter()
                .map(|c| definition(c, true))
                .collect::<Result<Vec<_>>>()?;
            for c in m.columns.iter().filter(|c| c.ty == DataType::Text) {
                defs.push(format!(
                    "{} TEXT{}",
                    q.quote(&format!("__dx_norm_{}", c.name)),
                    if c.nullable { "" } else { " NOT NULL" }
                ));
            }
            let pk = m.columns.iter().filter(|c| c.primary).collect::<Vec<_>>();
            if pk.len() > 1 {
                if pk.iter().any(|c| c.generated) {
                    return Err(Error::Migration("SQLite composite generated PK".into()));
                }
                defs.push(format!(
                    "PRIMARY KEY ({})",
                    pk.iter()
                        .map(|c| q.quote(c.name))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for c in m.columns.iter().filter(|c| c.unique && !c.primary) {
                defs.push(format!("UNIQUE ({})", q.quote(c.name)));
            }
            for c in m.columns {
                if let Some(fk) = c.fk {
                    let mut constraint = format!(
                        "FOREIGN KEY ({}) REFERENCES {} ({})",
                        q.quote(c.name),
                        q.quote(fk.table),
                        q.quote(fk.column),
                    );
                    if let Some(action) = fk.on_delete {
                        constraint.push_str(&format!(" ON DELETE {action}"));
                    }
                    if let Some(action) = fk.on_update {
                        constraint.push_str(&format!(" ON UPDATE {action}"));
                    }
                    defs.push(constraint);
                }
            }
            let mut statements = vec![format!(
                "CREATE TABLE {} ({})",
                q.quote(m.table),
                defs.join(", ")
            )];
            for c in m
                .columns
                .iter()
                .filter(|c| c.index && !c.primary && !c.unique)
            {
                let idx_name = format!("idx_{}_{}", m.table, c.name);
                statements.push(format!(
                    "CREATE INDEX IF NOT EXISTS {} ON {} ({})",
                    q.quote(&idx_name),
                    q.quote(m.table),
                    q.quote(c.name),
                ));
            }
            statements.extend(crate::schema::plan_indexes(
                m,
                q,
                &TenantContext::Global,
                &[],
            )?);
            return Ok(SyncPlan { statements });
        }
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info({})", q.quote(m.table)))
            .map_err(err)?;
        let live = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        let count: i64 = self
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {}", q.quote(m.table)),
                [],
                |r| r.get(0),
            )
            .map_err(err)?;
        let mut statements = Vec::new();
        for c in m.columns {
            if let Some((_, ty, notnull, pk)) = live.iter().find(|(n, _, _, _)| n == c.name) {
                let expected = match c.ty {
                    DataType::I64 | DataType::Bool => "INTEGER",
                    DataType::Text => "TEXT",
                    DataType::Bytes => "BLOB",
                };
                if ty.to_uppercase() != expected
                    || ((*notnull != 0) != !c.nullable && *pk == 0)
                    || ((*pk != 0) != c.primary)
                {
                    return Err(Error::Migration(format!("incompatible column {}", c.name)));
                }
            } else {
                if c.primary || c.generated || (!c.nullable && count > 0) {
                    return Err(Error::Migration(format!(
                        "cannot safely add column {}",
                        c.name
                    )));
                }
                statements.push(format!(
                    "ALTER TABLE {} ADD COLUMN {}",
                    q.quote(m.table),
                    definition(c, false)?
                ));
            }
        }
        for c in m.columns.iter().filter(|c| c.ty == DataType::Text) {
            let name = format!("__dx_norm_{}", c.name);
            if !live.iter().any(|(n, _, _, _)| *n == name) {
                if !c.nullable && count > 0 {
                    return Err(Error::Migration(
                        "normalized column requires backfill".into(),
                    ));
                }
                statements.push(format!(
                    "ALTER TABLE {} ADD COLUMN {} TEXT{}",
                    q.quote(m.table),
                    q.quote(&name),
                    if c.nullable { "" } else { " NOT NULL" }
                ));
            }
        }
        statements.extend(crate::schema::plan_indexes(
            m,
            q,
            &TenantContext::Global,
            &self.live_indexes(m.table)?,
        )?);
        Ok(SyncPlan { statements })
    }
    fn live_indexes(&self, table: &str) -> Result<Vec<crate::schema::LiveIndex>> {
        let q = Dialect::Sqlite;
        let mut list = self
            .conn
            .prepare(&format!("PRAGMA index_list({})", q.quote(table)))
            .map_err(err)?;
        let names = list
            .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0)))
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        let mut flat = Vec::new();
        for (name, unique) in names {
            let mut info = self
                .conn
                .prepare(&format!("PRAGMA index_info({})", q.quote(&name)))
                .map_err(err)?;
            let columns = info
                .query_map([], |r| r.get::<_, Option<String>>(2))
                .map_err(err)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(err)?;
            for column in columns.into_iter().flatten() {
                flat.push((name.clone(), unique, column));
            }
        }
        Ok(crate::schema::collect_indexes(flat))
    }
    pub fn sync<M: Model>(&mut self, mode: SyncMode) -> Result<SyncPlan> {
        if mode == SyncMode::Off {
            return Ok(SyncPlan { statements: vec![] });
        }
        // BEGIN IMMEDIATE serializes plan+DDL against other SQLite writers.
        self.conn.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
        let result = (|| {
            let plan = self.plan::<M>()?;
            if mode == SyncMode::ValidateOnly && !plan.statements.is_empty() {
                return Err(Error::Migration("schema is not synchronized".into()));
            }
            for s in &plan.statements {
                self.conn.execute_batch(s).map_err(err)?;
            }
            Ok(plan)
        })();
        match result {
            Ok(plan) => {
                self.conn.execute_batch("COMMIT").map_err(err)?;
                Ok(plan)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
    pub fn insert<M: Record>(&self, item: &M, tenant: &TenantContext) -> Result<i64> {
        let command = crate::model_ops::insert(item, Dialect::Sqlite, tenant)?;
        let generated = M::META.columns.iter().any(|c| c.generated);
        if generated {
            let values = command.values().iter().map(sql_value).collect::<Vec<_>>();
            let id = self
                .conn
                .query_row(command.sql(), params_from_iter(values), |r| r.get(0))
                .map_err(|e| err(e).enrich_with_model(&M::META))?;
            crate::notify_mutation(crate::MutationOp::Insert, &M::META);
            return Ok(id);
        }
        self.execute(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        crate::notify_mutation(crate::MutationOp::Insert, &M::META);
        Ok(self.conn.last_insert_rowid())
    }
    pub fn select<M: FromRow>(&self, q: &QueryBuilder<M>, tenant: &TenantContext) -> Result<Vec<M>> {
        let cmd = q.build_select(Dialect::Sqlite, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.iter().map(M::from_row).collect()
    }
    pub fn first<M: FromRow>(
        &self,
        q: &QueryBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<Option<M>> {
        let cmd = q.clone().limit(1).build_select(Dialect::Sqlite, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.first().map(M::from_row).transpose()
    }
    pub fn count<M: Model>(&self, q: &QueryBuilder<M>, tenant: &TenantContext) -> Result<u64> {
        let cmd = q.build_count(Dialect::Sqlite, tenant)?;
        let rows = self
            .query(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        match rows.first().and_then(|r| r.get("cnt")) {
            Some(Value::I64(n)) => Ok(*n as u64),
            _ => Ok(0),
        }
    }
    pub fn delete_where<M: Model>(
        &self,
        q: &QueryBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<u64> {
        let cmd = q.build_delete(Dialect::Sqlite, tenant)?;
        let n = self
            .execute(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(crate::MutationOp::Delete, &M::META);
        }
        Ok(n)
    }
    pub fn update_where<M: Model>(
        &self,
        u: &UpdateBuilder<M>,
        tenant: &TenantContext,
    ) -> Result<u64> {
        let cmd = u.build(Dialect::Sqlite, tenant)?;
        let n = self
            .execute(&cmd)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(crate::MutationOp::Update, &M::META);
        }
        Ok(n)
    }
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        match result {
            Ok(Ok(v)) => {
                self.conn.execute_batch("COMMIT").map_err(err)?;
                Ok(v)
            }
            Ok(Err(e)) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
            Err(p) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                std::panic::resume_unwind(p)
            }
        }
    }
}
