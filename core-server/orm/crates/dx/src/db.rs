use crate::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};

const GLOBAL: TenantContext = TenantContext::Global;

type Row = BTreeMap<String, Value>;
type Job = Box<dyn FnOnce(&mut Engine) + Send>;

enum Engine {
    #[cfg(feature = "sqlite")]
    Sqlite(crate::sqlite::Database),
    #[cfg(feature = "servers")]
    Postgres(crate::servers::Postgres),
    #[cfg(feature = "servers")]
    Mssql(crate::servers::Mssql),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Sqlite,
    Postgres,
    Mssql,
}

impl Provider {
    pub fn dialect(self) -> Dialect {
        match self {
            Provider::Sqlite => Dialect::Sqlite,
            Provider::Postgres => Dialect::Postgres,
            Provider::Mssql => Dialect::Mssql,
        }
    }

    fn of(url: &str) -> Result<Self> {
        let scheme = url.split(':').next().unwrap_or_default().to_ascii_lowercase();
        match scheme.as_str() {
            "sqlite" => Ok(Provider::Sqlite),
            "postgres" | "postgresql" => Ok(Provider::Postgres),
            "mssql" | "sqlserver" => Ok(Provider::Mssql),
            _ => Err(Error::Unsupported(format!(
                "database url must start with sqlite:, postgres:// or mssql:// (got `{scheme}:`)"
            ))),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DbOptions {
    pub url: Option<String>,
    pub provider: Option<String>,
    pub server: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    pub path: Option<String>,
    pub pool: Option<usize>,
}

impl DbOptions {
    pub fn url(&self) -> Result<String> {
        if let Some(url) = &self.url {
            return Ok(url.clone());
        }
        let provider = self.provider.as_deref().ok_or_else(|| {
            Error::Validation("database settings need `url` or `provider`".into())
        })?;
        let need = |value: &Option<String>, name: &str| {
            value.clone().ok_or_else(|| {
                Error::Validation(format!("database setting `{name}` is required for {provider}"))
            })
        };
        match Provider::of(&format!("{provider}:"))? {
            Provider::Sqlite => Ok(format!(
                "sqlite:{}",
                self.path.as_deref().unwrap_or(":memory:")
            )),
            kind => {
                let scheme = if kind == Provider::Postgres { "postgres" } else { "mssql" };
                let default_port = if kind == Provider::Postgres { 5432 } else { 1433 };
                Ok(format!(
                    "{scheme}://{}:{}@{}:{}/{}",
                    encode(&need(&self.username, "username")?),
                    encode(&self.password.clone().unwrap_or_default()),
                    need(&self.server, "server")?,
                    self.port.unwrap_or(default_port),
                    encode(&need(&self.database, "database")?)
                ))
            }
        }
    }
}

impl Engine {
    fn open(url: &str) -> Result<Self> {
        match Provider::of(url)? {
            #[cfg(feature = "sqlite")]
            Provider::Sqlite => {
                let path = url
                    .trim_start_matches("sqlite:")
                    .trim_start_matches("//");
                if path.is_empty() || path == ":memory:" {
                    Ok(Engine::Sqlite(crate::sqlite::Database::memory()?))
                } else {
                    Ok(Engine::Sqlite(crate::sqlite::Database::open(path)?))
                }
            }
            #[cfg(feature = "servers")]
            Provider::Postgres => Ok(Engine::Postgres(crate::servers::Postgres::connect(url)?)),
            #[cfg(feature = "servers")]
            Provider::Mssql => Ok(Engine::Mssql(crate::servers::Mssql::connect(mssql_config(
                url,
            )?)?)),
            #[allow(unreachable_patterns)]
            other => Err(Error::Unsupported(format!(
                "{other:?} support is not compiled in; enable the matching feature of dx"
            ))),
        }
    }

    fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(_) => Dialect::Sqlite,
            #[cfg(feature = "servers")]
            Engine::Postgres(_) => Dialect::Postgres,
            #[cfg(feature = "servers")]
            Engine::Mssql(_) => Dialect::Mssql,
        }
    }

    fn query(&mut self, command: &Command) -> Result<Vec<Row>> {
        match self {
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(db) => db.query(command),
            #[cfg(feature = "servers")]
            Engine::Postgres(db) => db.query(command),
            #[cfg(feature = "servers")]
            Engine::Mssql(db) => db.query(command),
        }
    }

    fn execute(&mut self, command: &Command) -> Result<u64> {
        match self {
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(db) => db.execute(command),
            #[cfg(feature = "servers")]
            Engine::Postgres(db) => db.execute(command),
            #[cfg(feature = "servers")]
            Engine::Mssql(db) => db.execute(command),
        }
    }

    fn batch(&mut self, sql: &str) -> Result<()> {
        match self {
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(db) => db.setup_batch(sql),
            #[cfg(feature = "servers")]
            Engine::Postgres(db) => db.setup_batch(sql),
            #[cfg(feature = "servers")]
            Engine::Mssql(db) => db.setup_batch(sql),
        }
    }

    fn sync<M: Model>(&mut self, tenant: &TenantContext) -> Result<()> {
        let schema = matches!(tenant, TenantContext::Schema(_));
        match self {
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(_) if schema => Err(Error::Unsupported(
                "schema tenancy needs PostgreSQL or SQL Server; SQLite has no schemas".into(),
            )),
            #[cfg(feature = "sqlite")]
            Engine::Sqlite(db) => db.sync::<M>(crate::sqlite::SyncMode::Additive).map(drop),
            #[cfg(feature = "servers")]
            Engine::Postgres(db) if schema => db.sync_in::<M>(tenant).map(drop),
            #[cfg(feature = "servers")]
            Engine::Postgres(db) => db.sync::<M>().map(drop),
            #[cfg(feature = "servers")]
            Engine::Mssql(db) if schema => db.sync_in::<M>(tenant).map(drop),
            #[cfg(feature = "servers")]
            Engine::Mssql(db) => db.sync::<M>().map(drop),
        }
    }
}

pub struct Session<'a> {
    engine: &'a mut Engine,
    tenant: TenantContext,
}

impl Session<'_> {
    pub fn dialect(&self) -> Dialect {
        self.engine.dialect()
    }

    pub fn tenant(&self) -> &TenantContext {
        &self.tenant
    }

    fn scope<M: Model>(&self) -> TenantContext {
        scope_for::<M>(&self.tenant)
    }

    pub fn insert<M: Record>(&mut self, item: &M) -> Result<i64> {
        let tenant = self.scope::<M>();
        let filled;
        let item = match (&tenant, tenant_column::<M>()) {
            (TenantContext::Schema(schema), Some((index, column))) => {
                let mut values = item.values();
                values[index] = tenant_value(schema.tenant_id(), column)?;
                filled = M::from_values(&values)?;
                &filled
            }
            _ => item,
        };
        let command = crate::model_ops::insert(item, self.dialect(), &tenant)?;
        let generated = M::META.columns.iter().any(|c| c.generated);
        let id = if generated {
            let rows = self
                .engine
                .query(&command)
                .map_err(|e| e.enrich_with_model(&M::META))?;
            match rows.first().and_then(|row| row.values().next()) {
                Some(Value::I64(id)) => *id,
                _ => 0,
            }
        } else {
            self.engine
                .execute(&command)
                .map_err(|e| e.enrich_with_model(&M::META))?;
            0
        };
        crate::notify_mutation(MutationOp::Insert, &M::META);
        Ok(id)
    }

    pub fn select<M: FromRow>(&mut self, query: &QueryBuilder<M>) -> Result<Vec<M>> {
        let command = query.build_select(self.dialect(), &self.scope::<M>())?;
        let rows = self
            .engine
            .query(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.iter().map(M::from_row).collect()
    }

    pub fn first<M: FromRow>(&mut self, query: &QueryBuilder<M>) -> Result<Option<M>> {
        let command = query
            .clone()
            .limit(1)
            .build_select(self.dialect(), &self.scope::<M>())?;
        let rows = self
            .engine
            .query(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.first().map(M::from_row).transpose()
    }

    pub fn project<M: Model, P: Project<M>>(
        &mut self,
        query: &QueryBuilder<M>,
        projection: &P,
    ) -> Result<Vec<P::Output>> {
        let command = query.build_project(projection, self.dialect(), &self.scope::<M>())?;
        let rows = self
            .engine
            .query(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        rows.iter()
            .map(|row| {
                let mut at = 0;
                P::decode(row, &mut at)
            })
            .collect()
    }

    pub fn count<M: Model>(&mut self, query: &QueryBuilder<M>) -> Result<u64> {
        let command = query.build_count(self.dialect(), &self.scope::<M>())?;
        let rows = self
            .engine
            .query(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        match rows.first().and_then(|row| row.values().next()) {
            Some(Value::I64(n)) => Ok(*n as u64),
            _ => Ok(0),
        }
    }

    pub fn update<M: Model>(&mut self, update: &UpdateBuilder<M>) -> Result<u64> {
        let command = update.build(self.dialect(), &self.scope::<M>())?;
        let n = self
            .engine
            .execute(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(MutationOp::Update, &M::META);
        }
        Ok(n)
    }

    pub fn delete<M: Model>(&mut self, query: &QueryBuilder<M>) -> Result<u64> {
        let command = query.build_delete(self.dialect(), &self.scope::<M>())?;
        let n = self
            .engine
            .execute(&command)
            .map_err(|e| e.enrich_with_model(&M::META))?;
        if n > 0 {
            crate::notify_mutation(MutationOp::Delete, &M::META);
        }
        Ok(n)
    }
}

#[derive(Clone)]
pub struct Db {
    jobs: mpsc::Sender<Job>,
    provider: Provider,
}

impl Db {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_pool(url, 0).await
    }

    pub async fn open(options: &DbOptions) -> Result<Self> {
        Self::connect_pool(&options.url()?, options.pool.unwrap_or(0)).await
    }

    pub async fn connect_pool(url: &str, size: usize) -> Result<Self> {
        let provider = Provider::of(url)?;
        let size = match (provider, size) {
            (Provider::Sqlite, _) => 1,
            (_, 0) => 4,
            (_, n) => n,
        };
        let (jobs, inbox) = mpsc::channel::<Job>();
        let inbox = Arc::new(Mutex::new(inbox));
        let mut starting = Vec::with_capacity(size);
        for index in 0..size {
            let (ready, started) = tokio::sync::oneshot::channel::<Result<()>>();
            let inbox = Arc::clone(&inbox);
            let url = url.to_owned();
            std::thread::Builder::new()
                .name(format!("dx-db-{index}"))
                .spawn(move || worker(&url, &inbox, ready))
                .map_err(|e| Error::Database(format!("cannot start database worker: {e}")))?;
            starting.push(started);
        }
        for started in starting {
            started
                .await
                .map_err(|_| Error::Database("database worker stopped while connecting".into()))??;
        }
        Ok(Self { jobs, provider })
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    async fn submit<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Engine) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let stopped = || Error::Database("database worker stopped".into());
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.jobs
            .send(Box::new(move |engine| {
                let _ = reply.send(work(engine));
            }))
            .map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Session<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.run_in(&GLOBAL, work).await
    }

    pub async fn run_in<T: Send + 'static>(
        &self,
        tenant: &TenantContext,
        work: impl FnOnce(&mut Session<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let tenant = tenant.clone();
        self.submit(move |engine| work(&mut Session { engine, tenant }))
            .await
    }

    pub async fn transaction<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Session<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.transaction_in(&GLOBAL, work).await
    }

    pub async fn transaction_in<T: Send + 'static>(
        &self,
        tenant: &TenantContext,
        work: impl FnOnce(&mut Session<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let tenant = tenant.clone();
        self.submit(move |engine| in_transaction(engine, tenant, work))
            .await
    }

    pub async fn sync<M: Model + 'static>(&self) -> Result<()> {
        self.sync_in::<M>(&GLOBAL).await
    }

    pub async fn sync_in<M: Model + 'static>(&self, tenant: &TenantContext) -> Result<()> {
        let tenant = scope_for::<M>(tenant);
        self.submit(move |engine| engine.sync::<M>(&tenant)).await
    }

    pub async fn insert<M: Record + Clone + Send + 'static>(&self, item: &M) -> Result<i64> {
        let item = item.clone();
        self.run(move |s| s.insert(&item)).await
    }

    pub async fn select<M: FromRow + Send + 'static>(&self, query: QueryBuilder<M>) -> Result<Vec<M>>
    where
        QueryBuilder<M>: Send,
    {
        self.run(move |s| s.select(&query)).await
    }

    pub async fn first<M: FromRow + Send + 'static>(
        &self,
        query: QueryBuilder<M>,
    ) -> Result<Option<M>>
    where
        QueryBuilder<M>: Send,
    {
        self.run(move |s| s.first(&query)).await
    }

    pub async fn count<M: Model + 'static>(&self, query: QueryBuilder<M>) -> Result<u64>
    where
        QueryBuilder<M>: Send,
    {
        self.run(move |s| s.count(&query)).await
    }

    pub async fn update<M: Model + 'static>(&self, update: UpdateBuilder<M>) -> Result<u64>
    where
        UpdateBuilder<M>: Send,
    {
        self.run(move |s| s.update(&update)).await
    }

    pub async fn delete<M: Model + 'static>(&self, query: QueryBuilder<M>) -> Result<u64>
    where
        QueryBuilder<M>: Send,
    {
        self.run(move |s| s.delete(&query)).await
    }
}

fn worker(url: &str, inbox: &Mutex<mpsc::Receiver<Job>>, ready: tokio::sync::oneshot::Sender<Result<()>>) {
    let mut engine = match Engine::open(url) {
        Ok(engine) => {
            let _ = ready.send(Ok(()));
            engine
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    loop {
        let job = match inbox.lock() {
            Ok(inbox) => inbox.recv(),
            Err(poisoned) => poisoned.into_inner().recv(),
        };
        match job {
            Ok(job) => job(&mut engine),
            Err(_) => return,
        }
    }
}

fn in_transaction<T>(
    engine: &mut Engine,
    tenant: TenantContext,
    work: impl FnOnce(&mut Session<'_>) -> Result<T>,
) -> Result<T> {
    let (begin, commit, rollback) = match engine.dialect() {
        Dialect::Sqlite => ("BEGIN IMMEDIATE", "COMMIT", "ROLLBACK"),
        Dialect::Mssql => ("BEGIN TRANSACTION", "COMMIT", "ROLLBACK"),
        _ => ("BEGIN", "COMMIT", "ROLLBACK"),
    };
    engine.batch(begin)?;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut session = Session {
            engine: &mut *engine,
            tenant,
        };
        work(&mut session)
    }));
    match outcome {
        Ok(Ok(value)) => {
            engine.batch(commit)?;
            Ok(value)
        }
        Ok(Err(error)) => {
            let _ = engine.batch(rollback);
            Err(error)
        }
        Err(panic) => {
            let _ = engine.batch(rollback);
            std::panic::resume_unwind(panic)
        }
    }
}

pub(crate) fn tenant_column<M: Model>() -> Option<(usize, &'static Column)> {
    M::META.columns.iter().enumerate().find(|(_, c)| c.tenant)
}

pub(crate) fn tenant_value(tenant_id: &str, column: &Column) -> Result<Value> {
    match column.ty {
        DataType::I64 => tenant_id
            .parse::<i64>()
            .map(Value::I64)
            .map_err(|_| Error::Validation(format!("tenant `{tenant_id}` is not a number"))),
        DataType::Text => Ok(Value::Text(tenant_id.to_owned())),
        _ => Err(Error::Validation("tenant key must be a text or integer column".into())),
    }
}

pub(crate) fn scope_for<M: Model>(tenant: &TenantContext) -> TenantContext {
    match tenant {
        TenantContext::Field(value) => match tenant_column::<M>() {
            Some((_, column)) => match value {
                Value::Text(text) => tenant_value(text, column)
                    .map(TenantContext::Field)
                    .unwrap_or_else(|_| tenant.clone()),
                _ => tenant.clone(),
            },
            None => TenantContext::Global,
        },
        other => other.clone(),
    }
}

#[cfg(feature = "servers")]
fn mssql_config(url: &str) -> Result<tiberius::Config> {
    let invalid = || Error::Validation("mssql url must look like mssql://user:password@host:port/database".into());
    let rest = url.split_once("://").map(|(_, rest)| rest).ok_or_else(invalid)?;
    let (credentials, address) = rest.rsplit_once('@').ok_or_else(invalid)?;
    let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
    let (host_port, database) = address.split_once('/').unwrap_or((address, ""));
    let (host, port) = match host_port.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().map_err(|_| invalid())?),
        None => (host_port, 1433),
    };
    let mut config = tiberius::Config::new();
    config.host(host);
    config.port(port);
    if !database.is_empty() {
        config.database(decode(database));
    }
    config.authentication(tiberius::AuthMethod::sql_server(decode(user), decode(password)));
    config.trust_cert();
    Ok(config)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(feature = "servers")]
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
