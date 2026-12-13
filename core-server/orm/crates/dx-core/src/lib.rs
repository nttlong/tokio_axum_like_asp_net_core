//! Runtime descriptors and bounded alias request rendering. No SQL parser dependency.
pub mod db_error;
pub mod linq;
pub mod tenant;
pub use db_error::{DbError, DbErrorType};
pub use linq::{sql_types, CastTarget, CastsTo, Col, Computed, Expr, FromRow, FromRowValue, IntoColValue, IntoText, Operand, OrderBy, Part, Piece, Project, QueryBuilder, Set, TextCol, TextExpr, UpdateBuilder};
use serde::{Deserialize, Serialize};
pub use tenant::{SchemaTenant, TenantRegistry, schema_name, tenant_table};
use std::sync::{Arc, OnceLock, RwLock};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutationOp {
    Insert,
    Update,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutationEvent {
    pub op: MutationOp,
    pub table: &'static str,
    pub model: &'static str,
}

pub type MutationHook = Arc<dyn Fn(&MutationEvent) + Send + Sync>;

fn hook_registry() -> &'static RwLock<Vec<MutationHook>> {
    static HOOKS: OnceLock<RwLock<Vec<MutationHook>>> = OnceLock::new();
    HOOKS.get_or_init(|| RwLock::new(Vec::new()))
}

/// Registers a global ORM mutation hook notified after successful `insert`, `update`, or `delete`.
pub fn on_mutation(hook: MutationHook) {
    if let Ok(mut guard) = hook_registry().write() {
        guard.push(hook);
    }
}

/// Dispatches an ORM mutation event to all registered hooks.
pub fn notify_mutation(op: MutationOp, meta: &ModelMeta) {
    let hooks = match hook_registry().read() {
        Ok(g) if !g.is_empty() => g.clone(),
        _ => return,
    };
    let event = MutationEvent {
        op,
        table: meta.table,
        model: meta.name,
    };
    for hook in hooks {
        hook(&event);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid query: {0}")]
    Validation(String),
    #[error("access denied: {0}")]
    Denied(String),
    #[error("unsupported feature: {0}")]
    Unsupported(String),
    #[error("migration required: {0}")]
    Migration(String),
    #[error("concurrency conflict")]
    Conflict,
    #[error("database error: {0}")]
    Database(String),
    #[error("{0}")]
    Db(Box<DbError>),
}

impl Error {
    pub fn db(err: DbError) -> Self {
        Self::Db(Box::new(err))
    }

    pub fn db_error(&self) -> Option<&DbError> {
        match self {
            Self::Db(e) => Some(e),
            _ => None,
        }
    }

    pub fn duplicate_error(&self) -> Option<&DbError> {
        self.db_error().filter(|e| e.is_duplicate())
    }

    pub fn reference_error(&self) -> Option<&DbError> {
        self.db_error().filter(|e| e.is_reference())
    }

    pub fn required_error(&self) -> Option<&DbError> {
        self.db_error().filter(|e| e.is_required())
    }

    pub fn limit_field_size_error(&self) -> Option<&DbError> {
        self.db_error().filter(|e| e.is_limit_field_size())
    }

    pub fn not_found_error(&self) -> Option<&DbError> {
        self.db_error().filter(|e| e.is_not_found())
    }

    pub fn is_duplicate(&self) -> bool {
        self.duplicate_error().is_some()
    }

    pub fn is_reference(&self) -> bool {
        self.reference_error().is_some()
    }

    pub fn is_required(&self) -> bool {
        self.required_error().is_some()
    }

    pub fn is_limit_field_size(&self) -> bool {
        self.limit_field_size_error().is_some()
    }

    pub fn is_not_found(&self) -> bool {
        self.not_found_error().is_some()
    }

    pub fn enrich_with_model(mut self, meta: &ModelMeta) -> Self {
        if let Self::Db(ref mut e) = self {
            e.enrich_with_model(meta);
        }
        self
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dialect {
    Mssql,
    Postgres,
    Sqlite,
}
impl Dialect {
    pub fn quote(self, name: &str) -> String {
        match self {
            Self::Mssql => format!("[{}]", name.replace(']', "]]")),
            _ => format!("\"{}\"", name.replace('"', "\"\"")),
        }
    }
    pub fn parameter(self, n: usize) -> String {
        match self {
            Self::Mssql => format!("@P{n}"),
            Self::Postgres => format!("${n}"),
            Self::Sqlite => format!("?{n}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataType {
    Bool,
    I64,
    Text,
    Bytes,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub table: &'static str,
    pub column: &'static str,
    pub on_delete: Option<&'static str>,
    pub on_update: Option<&'static str>,
}
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub field: &'static str,
    pub name: &'static str,
    pub ty: DataType,
    pub nullable: bool,
    pub primary: bool,
    pub generated: bool,
    pub tenant: bool,
    pub version: bool,
    pub length: Option<usize>,
    pub unique: bool,
    pub index: bool,
    pub fk: Option<ForeignKey>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexDef {
    pub name: &'static str,
    pub columns: &'static [&'static str],
    pub unique: bool,
}
#[derive(Debug)]
pub struct ModelMeta {
    pub name: &'static str,
    pub table: &'static str,
    pub columns: &'static [Column],
    pub indexes: &'static [IndexDef],
}
impl ModelMeta {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.name == name)
    }
    pub fn primary_key(&self) -> Vec<&'static str> {
        self.columns.iter().filter(|c| c.primary).map(|c| c.name).collect()
    }
}
pub trait Model {
    const META: ModelMeta;
}
pub trait Columns: Model {
    type Columns: Copy;
    const COLUMNS: Self::Columns;
}
pub trait Record: Model + Sized {
    fn values(&self) -> Vec<Value>;
    fn from_values(values: &[Value]) -> Result<Self>;
}
pub trait ToValue {
    fn to_value(&self) -> Value;
}
pub trait FromValue: Sized {
    fn from_value(value: &Value) -> Result<Self>;
}
macro_rules! integers {($($t:ty),*)=>{$(
    impl ToValue for $t{fn to_value(&self)->Value{Value::I64(*self as i64)}}
    impl FromValue for $t{fn from_value(v:&Value)->Result<Self>{if let Value::I64(i)=v{Self::try_from(*i).map_err(|_|Error::Validation("integer overflow".into()))}else{Err(Error::Validation("expected integer".into()))}}}
)*}}
integers!(i8, i16, i32, i64);
impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
}
impl FromValue for String {
    fn from_value(v: &Value) -> Result<Self> {
        if let Value::Text(s) = v {
            Ok(s.clone())
        } else {
            Err(Error::Validation("expected text".into()))
        }
    }
}
impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}
impl FromValue for bool {
    fn from_value(v: &Value) -> Result<Self> {
        match v {
            Value::Bool(b) => Ok(*b),
            Value::I64(0) => Ok(false),
            Value::I64(1) => Ok(true),
            _ => Err(Error::Validation("expected boolean".into())),
        }
    }
}
impl ToValue for Vec<u8> {
    fn to_value(&self) -> Value {
        Value::Bytes(self.clone())
    }
}
impl FromValue for Vec<u8> {
    fn from_value(v: &Value) -> Result<Self> {
        if let Value::Bytes(b) = v {
            Ok(b.clone())
        } else {
            Err(Error::Validation("expected bytes".into()))
        }
    }
}
impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(v) => v.to_value(),
            None => Value::Null,
        }
    }
}
impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: &Value) -> Result<Self> {
        if matches!(v, Value::Null) {
            Ok(None)
        } else {
            T::from_value(v).map(Some)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Null,
    Bool(bool),
    I64(i64),
    Text(String),
    Bytes(Vec<u8>),
}
impl Value {
    pub fn matches(&self, ty: DataType, nullable: bool) -> bool {
        matches!(
            (self, ty),
            (Self::Bool(_), DataType::Bool)
                | (Self::I64(_), DataType::I64)
                | (Self::Text(_), DataType::Text)
                | (Self::Bytes(_), DataType::Bytes)
        ) || (nullable && matches!(self, Self::Null))
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::I64(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Project,
    Filter,
    Join,
    Group,
    Sort,
    Aggregate,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceField<'a> {
    pub table: &'a str,
    pub occurrence: &'a str,
    pub field: &'a str,
}
#[derive(Clone, Copy, Debug)]
pub struct AccessField<'a> {
    pub source: SourceField<'a>,
    pub purpose: Purpose,
}
#[derive(Clone, Copy, Debug)]
pub struct Table<'a> {
    pub name: &'a str,
    pub occurrence: &'a str,
}
#[derive(Clone, Copy, Debug)]
pub struct OutputField<'a> {
    pub alias: &'a str,
    pub ty: DataType,
    pub nullable: bool,
    pub sources: &'a [SourceField<'a>],
    pub filterable: bool,
    pub sortable: bool,
    pub normalized_alias: Option<&'a str>,
    pub unique: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Parameter<'a> {
    pub name: &'a str,
    pub ty: DataType,
    pub nullable: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct SqlSet<'a> {
    pub mssql: &'a str,
    pub postgres: &'a str,
    pub sqlite: &'a str,
}
impl<'a> SqlSet<'a> {
    pub fn get(self, d: Dialect) -> &'a str {
        match d {
            Dialect::Mssql => self.mssql,
            Dialect::Postgres => self.postgres,
            Dialect::Sqlite => self.sqlite,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct SchemaSqlSet<'a> {
    pub mssql: &'a [&'a str],
    pub postgres: &'a [&'a str],
    pub sqlite: &'a [&'a str],
}
impl<'a> SchemaSqlSet<'a> {
    pub fn get(self, d: Dialect) -> &'a [&'a str] {
        match d {
            Dialect::Mssql => self.mssql,
            Dialect::Postgres => self.postgres,
            Dialect::Sqlite => self.sqlite,
        }
    }
}
#[derive(Debug)]
pub struct CompiledQuery<'a> {
    pub artifact_version: u32,
    pub id: &'a str,
    pub fingerprint: u64,
    pub sql: SqlSet<'a>,
    /// Compiler-generated fragments; each boundary is a physical-source schema slot.
    pub schema_sql: SchemaSqlSet<'a>,
    pub tables: &'a [Table<'a>],
    pub access: &'a [AccessField<'a>],
    pub outputs: &'a [OutputField<'a>],
    pub parameters: &'a [Parameter<'a>],
    pub auto_group: bool,
    pub group_expressions: &'a [&'a str],
    /// All sources tenant-bound at build time; a special parameter is required.
    pub field_tenant: bool,
}

pub const fn str_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}
pub const fn column(models: &[&ModelMeta], table: &str, name: &str) -> Column {
    let mut m = 0;
    while m < models.len() {
        if str_eq(models[m].table, table) {
            let mut c = 0;
            while c < models[m].columns.len() {
                let col = models[m].columns[c];
                if str_eq(col.name, name) {
                    return col;
                }
                c += 1;
            }
            panic!("DX query references an unknown model column");
        }
        m += 1;
    }
    panic!("DX query references an unregistered model");
}
pub const fn require_table(models: &[&ModelMeta], table: &str) {
    let mut i = 0;
    let mut found = 0;
    while i < models.len() {
        if str_eq(models[i].table, table) {
            found += 1;
        }
        i += 1;
    }
    if found != 1 {
        panic!("query requires exactly one registered model per table");
    }
}
pub const fn require_bool(ty: DataType) {
    if !matches!(ty, DataType::Bool) {
        panic!("Boolean expression required");
    }
}
pub const fn model_fingerprint(mut hash: u64, models: &[&ModelMeta]) -> u64 {
    let mut m = 0;
    while m < models.len() {
        let table = models[m].table.as_bytes();
        let mut i = 0;
        while i < table.len() {
            hash = (hash ^ table[i] as u64).wrapping_mul(0x100000001b3);
            i += 1;
        }
        let mut c = 0;
        while c < models[m].columns.len() {
            let col = models[m].columns[c];
            let name = col.name.as_bytes();
            let mut i = 0;
            while i < name.len() {
                hash = (hash ^ name[i] as u64).wrapping_mul(0x100000001b3);
                i += 1;
            }
            let flags = (col.ty as u64)
                | ((col.nullable as u64) << 8)
                | ((col.primary as u64) << 9)
                | ((col.tenant as u64) << 10)
                | ((col.generated as u64) << 11)
                | ((col.version as u64) << 12);
            hash = (hash ^ flags).wrapping_mul(0x100000001b3);
            hash = (hash
                ^ match col.length {
                    Some(n) => n as u64,
                    None => u64::MAX,
                })
            .wrapping_mul(0x100000001b3);
            c += 1;
        }
        m += 1;
    }
    hash
}
pub const fn single_primary(models: &[&ModelMeta], table: &str) -> bool {
    let mut i = 0;
    while i < models.len() {
        if str_eq(models[i].table, table) {
            let mut n = 0;
            let mut c = 0;
            while c < models[i].columns.len() {
                if models[i].columns[c].primary {
                    n += 1;
                }
                c += 1;
            }
            return n == 1;
        }
        i += 1;
    }
    false
}
pub const fn numeric(a: DataType, b: DataType) -> DataType {
    match (a, b) {
        (DataType::I64, DataType::I64) => DataType::I64,
        _ => panic!("DX arithmetic requires matching supported numeric types"),
    }
}
pub const fn require_same(a: DataType, b: DataType) {
    match (a, b) {
        (DataType::I64, DataType::I64)
        | (DataType::Text, DataType::Text)
        | (DataType::Bool, DataType::Bool)
        | (DataType::Bytes, DataType::Bytes) => (),
        _ => panic!("DX expression types do not match"),
    }
}

/// The host must implement decisions for every physical source and usage.
pub trait Policy {
    fn allow(&self, query: &str, source: &SourceField, purpose: Purpose) -> bool;
    fn allow_table(&self, _query: &str, _table: &Table) -> bool {
        false
    }
}
pub struct AllowAll;
impl Policy for AllowAll {
    fn allow(&self, _: &str, _: &SourceField, _: Purpose) -> bool {
        true
    }
    fn allow_table(&self, _: &str, _: &Table) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TenantContext {
    Global,
    Schema(SchemaTenant),
    Field(Value),
    /// Host-selected, isolated database connection. Query cannot change it.
    Database {
        id: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Filter {
    Eq { field: String, value: Value },
    Ne { field: String, value: Value },
    Gt { field: String, value: Value },
    Ge { field: String, value: Value },
    Lt { field: String, value: Value },
    Le { field: String, value: Value },
    Contains { field: String, value: String },
    In { field: String, values: Vec<Value> },
    IsNull { field: String },
    IsNotNull { field: String },
    And { items: Vec<Filter> },
    Or { items: Vec<Filter> },
    Not { item: Box<Filter> },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Asc,
    Desc,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sort {
    pub field: String,
    pub direction: Direction,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default)]
    pub filter: Option<Filter>,
    #[serde(default)]
    pub sort: Vec<Sort>,
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}
#[derive(Debug)]
pub struct Command {
    sql: String,
    values: Vec<Value>,
    query_id: String,
    tenant: Option<TenantContext>,
    dialect: Option<Dialect>,
}
impl Command {
    pub fn tenant_context(&self) -> Option<&TenantContext> {
        self.tenant.as_ref()
    }
    pub fn dialect(&self) -> Option<Dialect> {
        self.dialect
    }
    /// Privileged model/adapter constructor; do not expose raw SQL to application requests.
    pub fn scoped(sql: String, values: Vec<Value>, d: Dialect, tenant: &TenantContext) -> Self {
        Self {
            sql,
            values,
            query_id: "__model".into(),
            tenant: Some(tenant.clone()),
            dialect: Some(d),
        }
    }
    pub fn sql(&self) -> &str {
        &self.sql
    }
    pub fn values(&self) -> &[Value] {
        &self.values
    }
    pub fn query_id(&self) -> &str {
        &self.query_id
    }
    /// Explicit host-only raw escape hatch. Never pass SQL or identifiers from FE.
    pub fn trusted_setup(sql: String, values: Vec<Value>) -> Self {
        Self {
            sql,
            values,
            query_id: "__trusted_setup".into(),
            tenant: None,
            dialect: None,
        }
    }
}

pub fn normalize(s: &str) -> String {
    s.nfc().case_fold().collect::<String>().nfc().collect()
}

impl CompiledQuery<'_> {
    pub fn prepare(
        &self,
        d: Dialect,
        bindings: &[(&str, Value)],
        tenant: &TenantContext,
        request: &Request,
        policy: &dyn Policy,
    ) -> Result<Command> {
        let schema = schema_name(tenant, d)?;
        if schema.is_some() && self.field_tenant {
            return Err(Error::Denied(
                "field-bound query requires field context, not schema context".into(),
            ));
        }
        if schema.is_some() && self.tables.iter().any(|t| t.name.starts_with('#')) {
            return Err(Error::Unsupported(
                "temporary table cannot be schema routed".into(),
            ));
        }
        for table in self.tables {
            if !policy.allow_table(self.id, table) {
                return Err(Error::Denied("query table".into()));
            }
        }
        for a in self.access {
            if !policy.allow(self.id, &a.source, a.purpose) {
                return Err(Error::Denied("query source".into()));
            }
        }
        let mut values = Vec::new();
        if bindings.iter().any(|(n, _)| *n == "__dx_tenant") {
            return Err(Error::Validation("reserved tenant parameter".into()));
        }
        for p in self.parameters {
            let v = if p.name == "__dx_tenant" {
                match tenant {
                    TenantContext::Field(v) => v.clone(),
                    _ => return Err(Error::Denied("field tenant context required".into())),
                }
            } else {
                let found = bindings
                    .iter()
                    .filter(|(n, _)| *n == p.name)
                    .collect::<Vec<_>>();
                if found.len() != 1 {
                    return Err(Error::Validation(format!(
                        "missing or duplicate parameter {}",
                        p.name
                    )));
                }
                found[0].1.clone()
            };
            if !v.matches(p.ty, p.nullable) {
                return Err(Error::Validation(format!(
                    "invalid parameter type {}",
                    p.name
                )));
            }
            values.push(v);
        }
        if bindings
            .iter()
            .any(|(n, _)| !self.parameters.iter().any(|p| p.name == *n))
        {
            return Err(Error::Validation("unknown parameter".into()));
        }
        if matches!(tenant, TenantContext::Field(_)) && !self.field_tenant {
            return Err(Error::Denied(
                "query has no compiled field-tenant enforcement".into(),
            ));
        }
        if request.sort.len() > 8 {
            return Err(Error::Validation("too many sort fields".into()));
        }
        let mut r = Renderer {
            q: self,
            d,
            values,
            policy,
            nodes: 0,
        };
        let visible = self
            .outputs
            .iter()
            .map(|o| format!("{}.{}", d.quote("__dx"), d.quote(o.alias)))
            .collect::<Vec<_>>()
            .join(", ");
        let base = if let Some(schema) = schema {
            // No SQL parsing or search/replace: boundaries were emitted by the build compiler.
            let parts = self.schema_sql.get(d);
            if parts.len() < 2 {
                return Err(Error::Denied("missing compiled schema slots".into()));
            }
            parts.join(&format!("{}.", d.quote(schema)))
        } else {
            self.sql.get(d).to_owned()
        };
        let mut sql = format!("SELECT {visible} FROM ({}) AS {}", base, d.quote("__dx"));
        if let Some(f) = &request.filter {
            sql.push_str(" WHERE ");
            sql.push_str(&r.filter(f, 0)?);
        }
        let mut sorts = Vec::new();
        for s in &request.sort {
            let o = r.output(&s.field, Purpose::Sort)?;
            let e = format!("{}.{}", d.quote("__dx"), d.quote(o.alias));
            // Explicit NULLS LAST on every dialect, including MSSQL.
            sorts.push(format!("CASE WHEN {e} IS NULL THEN 1 ELSE 0 END ASC"));
            sorts.push(format!(
                "{e} {}",
                match s.direction {
                    Direction::Asc => "ASC",
                    Direction::Desc => "DESC",
                }
            ));
        }
        if !sorts.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&sorts.join(", "));
        }
        if request.page.is_some() || request.page_size.is_some() {
            let page = request.page.unwrap_or(1);
            let size = request.page_size.unwrap_or(50);
            if page == 0 || size == 0 || size > 200 {
                return Err(Error::Validation("invalid page/page_size".into()));
            }
            if sorts.is_empty() {
                return Err(Error::Validation(
                    "paging requires explicit deterministic sort including a unique output key"
                        .into(),
                ));
            }
            if !request
                .sort
                .iter()
                .any(|s| self.outputs.iter().any(|o| o.alias == s.field && o.unique))
            {
                return Err(Error::Validation(
                    "paging sort must include a proven unique output alias".into(),
                ));
            }
            let offset = (page as i64 - 1) * size as i64;
            match d {
                Dialect::Mssql => {
                    let a = r.bind(Value::I64(offset));
                    let b = r.bind(Value::I64(size as i64));
                    sql.push_str(&format!(" OFFSET {a} ROWS FETCH NEXT {b} ROWS ONLY"));
                }
                _ => {
                    let a = r.bind(Value::I64(size as i64));
                    let b = r.bind(Value::I64(offset));
                    sql.push_str(&format!(" LIMIT {a} OFFSET {b}"));
                }
            }
        }
        Ok(Command {
            sql,
            values: r.values,
            query_id: self.id.to_owned(),
            tenant: Some(tenant.clone()),
            dialect: Some(d),
        })
    }
}
struct Renderer<'a> {
    q: &'a CompiledQuery<'a>,
    d: Dialect,
    values: Vec<Value>,
    policy: &'a dyn Policy,
    nodes: usize,
}
impl<'a> Renderer<'a> {
    fn bind(&mut self, v: Value) -> String {
        self.values.push(v);
        self.d.parameter(self.values.len())
    }
    fn output(&self, name: &str, purpose: Purpose) -> Result<OutputField<'a>> {
        let out = self
            .q
            .outputs
            .iter()
            .find(|o| o.alias == name)
            .ok_or_else(|| Error::Validation("unknown output alias".into()))?;
        if (purpose == Purpose::Filter && !out.filterable)
            || (purpose == Purpose::Sort && !out.sortable)
        {
            return Err(Error::Denied("alias capability".into()));
        }
        for s in out.sources {
            if !self.policy.allow(self.q.id, s, purpose) {
                return Err(Error::Denied("alias source".into()));
            }
        }
        Ok(*out)
    }
    fn filter(&mut self, f: &Filter, depth: usize) -> Result<String> {
        self.nodes += 1;
        if depth > 16 || self.nodes > 128 {
            return Err(Error::Validation("filter complexity limit".into()));
        }
        match f {
            Filter::And { items } | Filter::Or { items } => {
                if items.is_empty() {
                    return Err(Error::Validation("empty Boolean group".into()));
                }
                let mut parts = Vec::new();
                for i in items {
                    parts.push(self.filter(i, depth + 1)?);
                }
                Ok(format!(
                    "({})",
                    parts.join(if matches!(f, Filter::And { .. }) {
                        " AND "
                    } else {
                        " OR "
                    })
                ))
            }
            Filter::Not { item } => Ok(format!("NOT ({})", self.filter(item, depth + 1)?)),
            _ => {
                let field = match f {
                    Filter::Eq { field, .. }
                    | Filter::Ne { field, .. }
                    | Filter::Gt { field, .. }
                    | Filter::Ge { field, .. }
                    | Filter::Lt { field, .. }
                    | Filter::Le { field, .. }
                    | Filter::Contains { field, .. }
                    | Filter::In { field, .. }
                    | Filter::IsNull { field }
                    | Filter::IsNotNull { field } => field,
                    _ => unreachable!(),
                };
                let out = self.output(field, Purpose::Filter)?;
                let col = format!("{}.{}", self.d.quote("__dx"), self.d.quote(out.alias));
                match f {
                    Filter::IsNull { .. } => Ok(format!("{col} IS NULL")),
                    Filter::IsNotNull { .. } => Ok(format!("{col} IS NOT NULL")),
                    Filter::Contains { value, .. } => {
                        if out.ty != DataType::Text || value.trim().is_empty() {
                            return Err(Error::Validation(
                                "contains requires text and a nonblank keyword".into(),
                            ));
                        }
                        let p = self.bind(Value::Text(normalize(value)));
                        if let Some(alias) = out.normalized_alias {
                            let n = format!("{}.{}", self.d.quote("__dx"), self.d.quote(alias));
                            Ok(match self.d {
                                Dialect::Mssql => format!(
                                    "CHARINDEX({p} COLLATE Latin1_General_100_BIN2, {n} COLLATE Latin1_General_100_BIN2) > 0"
                                ),
                                Dialect::Postgres => format!("strpos({n}, {p}) > 0"),
                                Dialect::Sqlite => format!("instr({n}, {p}) > 0"),
                            })
                        } else if self.d == Dialect::Sqlite {
                            Ok(format!("instr(dx_normalize({col}), {p}) > 0"))
                        } else {
                            Err(Error::Unsupported(
                                "contains requires normalize output declaration for this backend"
                                    .into(),
                            ))
                        }
                    }
                    Filter::In { values, .. } => {
                        if values.is_empty() || values.len() > 256 {
                            return Err(Error::Validation("IN size must be 1..256".into()));
                        }
                        let mut ps = Vec::new();
                        for v in values {
                            if matches!(v, Value::Null) || !v.matches(out.ty, false) {
                                return Err(Error::Validation("invalid IN value".into()));
                            }
                            ps.push(self.bind(v.clone()));
                        }
                        Ok(format!("{col} IN ({})", ps.join(", ")))
                    }
                    _ => {
                        let (v, op) = match f {
                            Filter::Eq { value, .. } => (value, "="),
                            Filter::Ne { value, .. } => (value, "<>"),
                            Filter::Gt { value, .. } => (value, ">"),
                            Filter::Ge { value, .. } => (value, ">="),
                            Filter::Lt { value, .. } => (value, "<"),
                            Filter::Le { value, .. } => (value, "<="),
                            _ => unreachable!(),
                        };
                        if matches!(v, Value::Null) || !v.matches(out.ty, false) {
                            return Err(Error::Validation(
                                "invalid comparison value; use is_null".into(),
                            ));
                        }
                        if matches!(out.ty, DataType::Bytes | DataType::Bool)
                            && op != "="
                            && op != "<>"
                        {
                            return Err(Error::Validation(
                                "operator not supported for type".into(),
                            ));
                        }
                        let p = self.bind(v.clone());
                        Ok(format!("{col} {op} {p}"))
                    }
                }
            }
        }
    }
}
