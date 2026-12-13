use crate::db::{Db, scope_for};
use crate::*;
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
use tokio::sync::OnceCell;

type RepoSlot = Arc<OnceCell<Arc<dyn Any + Send + Sync>>>;

pub trait Repo: Sized + Send + Sync + 'static {
    fn open(db: &Db, tenant: &TenantContext) -> Self;

    fn sync(db: &Db, tenant: &TenantContext) -> impl Future<Output = Result<()>> + Send;
}

pub struct Records<M> {
    db: Db,
    tenant: TenantContext,
    model: PhantomData<fn() -> M>,
}

impl<M> Clone for Records<M> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            tenant: self.tenant.clone(),
            model: PhantomData,
        }
    }
}

impl<M> Records<M>
where
    M: Record + FromRow + Columns + Clone + Send + 'static,
    QueryBuilder<M>: Send,
    UpdateBuilder<M>: Send,
{
    pub fn new(db: Db, tenant: TenantContext) -> Self {
        let tenant = scope_for::<M>(&tenant);
        Self {
            db,
            tenant,
            model: PhantomData,
        }
    }

    pub fn tenant(&self) -> &TenantContext {
        &self.tenant
    }

    pub fn all(&self) -> Query<M> {
        Query {
            table: self.clone(),
            builder: QueryBuilder::new(),
        }
    }

    pub fn filter(&self, condition: impl FnOnce(M::Columns) -> Expr<M>) -> Query<M> {
        self.all().filter(condition)
    }

    pub async fn first(&self, condition: impl FnOnce(M::Columns) -> Expr<M>) -> Result<Option<M>> {
        self.filter(condition).first().await
    }

    pub async fn to_list(&self) -> Result<Vec<M>> {
        self.all().to_list().await
    }

    pub async fn count(&self) -> Result<u64> {
        self.all().count().await
    }

    pub async fn select<P>(&self, pick: impl FnOnce(M::Columns) -> P) -> Result<Vec<P::Output>>
    where
        P: Project<M> + Send + 'static,
        P::Output: Send + 'static,
    {
        self.all().select(pick).await
    }

    pub async fn insert(&self, item: &M) -> Result<i64> {
        let item = item.clone();
        self.db
            .run_in(&self.tenant, move |s| s.insert(&item))
            .await
    }

    pub async fn insert_many(&self, items: &[M]) -> Result<Vec<i64>> {
        let items = items.to_vec();
        self.db
            .transaction_in(&self.tenant, move |s| {
                items.iter().map(|item| s.insert(item)).collect()
            })
            .await
    }

    pub async fn update(
        &self,
        condition: impl FnOnce(M::Columns) -> Expr<M>,
        changes: impl FnOnce(M::Columns) -> Vec<Set<M>>,
    ) -> Result<u64> {
        let mut update = UpdateBuilder::<M>::new().filter(condition(M::COLUMNS));
        for change in changes(M::COLUMNS) {
            update = update.set(change);
        }
        self.db
            .run_in(&self.tenant, move |s| s.update(&update))
            .await
    }

    pub async fn delete(&self, condition: impl FnOnce(M::Columns) -> Expr<M>) -> Result<u64> {
        self.filter(condition).delete().await
    }
}

pub struct Query<M: Model> {
    table: Records<M>,
    builder: QueryBuilder<M>,
}

impl<M> Query<M>
where
    M: Record + FromRow + Columns + Clone + Send + 'static,
    QueryBuilder<M>: Send,
    UpdateBuilder<M>: Send,
{
    pub fn filter(mut self, condition: impl FnOnce(M::Columns) -> Expr<M>) -> Self {
        self.builder = self.builder.filter(condition(M::COLUMNS));
        self
    }

    pub fn order_by(mut self, order: impl FnOnce(M::Columns) -> OrderBy<M>) -> Self {
        self.builder = self.builder.order_by(order(M::COLUMNS));
        self
    }

    pub fn skip(mut self, count: u64) -> Self {
        self.builder = self.builder.offset(count);
        self
    }

    pub fn take(mut self, count: u64) -> Self {
        self.builder = self.builder.limit(count);
        self
    }

    pub async fn first(self) -> Result<Option<M>> {
        let builder = self.builder;
        self.table
            .db
            .run_in(&self.table.tenant, move |s| s.first(&builder))
            .await
    }

    pub async fn to_list(self) -> Result<Vec<M>> {
        let builder = self.builder;
        self.table
            .db
            .run_in(&self.table.tenant, move |s| s.select(&builder))
            .await
    }

    pub async fn select<P>(self, pick: impl FnOnce(M::Columns) -> P) -> Result<Vec<P::Output>>
    where
        P: Project<M> + Send + 'static,
        P::Output: Send + 'static,
    {
        let projection = pick(M::COLUMNS);
        let builder = self.builder;
        self.table
            .db
            .run_in(&self.table.tenant, move |s| s.project(&builder, &projection))
            .await
    }

    pub async fn count(self) -> Result<u64> {
        let builder = self.builder;
        self.table
            .db
            .run_in(&self.table.tenant, move |s| s.count(&builder))
            .await
    }

    pub async fn delete(self) -> Result<u64> {
        let builder = self.builder;
        self.table
            .db
            .run_in(&self.table.tenant, move |s| s.delete(&builder))
            .await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tenancy {
    None,
    Schema,
    Field,
    Database,
}

impl std::str::FromStr for Tenancy {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "single" => Ok(Tenancy::None),
            "schema" | "bridge" => Ok(Tenancy::Schema),
            "field" | "shared" => Ok(Tenancy::Field),
            "database" | "silo" => Ok(Tenancy::Database),
            other => Err(Error::Validation(format!(
                "unknown tenancy `{other}`; use none, schema (bridge), field (shared) or database (silo)"
            ))),
        }
    }
}

pub struct Tenants {
    db: Db,
    tenancy: Tenancy,
    registry: Mutex<TenantRegistry>,
    repos: Mutex<HashMap<(TypeId, String), RepoSlot>>,
}

impl Tenants {
    pub fn new(db: Db, tenancy: Tenancy) -> Result<Self> {
        if tenancy == Tenancy::Database {
            return Err(Error::Unsupported(
                "silo tenancy (one database per tenant) is not implemented yet".into(),
            ));
        }
        Ok(Self {
            db,
            tenancy,
            registry: Mutex::new(TenantRegistry::new()),
            repos: Mutex::new(HashMap::new()),
        })
    }

    pub fn tenancy(&self) -> Tenancy {
        self.tenancy
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn context(&self, tenant: &str) -> Result<TenantContext> {
        match self.tenancy {
            Tenancy::None => Ok(TenantContext::Field(Value::Text(String::new()))),
            Tenancy::Field => {
                if tenant.trim().is_empty() {
                    return Err(Error::Denied("tenant is required".into()));
                }
                Ok(TenantContext::Field(Value::Text(tenant.to_owned())))
            }
            Tenancy::Schema => {
                let mut registry = self
                    .registry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match registry.resolve(tenant) {
                    Ok(context) => Ok(context),
                    Err(_) => {
                        registry.register_schema(tenant, tenant)?;
                        registry.resolve(tenant)
                    }
                }
            }
            Tenancy::Database => Err(Error::Unsupported(
                "silo tenancy (one database per tenant) is not implemented yet".into(),
            )),
        }
    }

    pub async fn repo<R: Repo>(&self, tenant: &str) -> Result<Arc<R>> {
        let key = (
            TypeId::of::<R>(),
            match self.tenancy {
                Tenancy::None => String::new(),
                _ => tenant.to_owned(),
            },
        );
        let cell = self
            .repos
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(key)
            .or_default()
            .clone();
        let shared = cell
            .get_or_try_init(|| async {
                let context = self.context(tenant)?;
                R::sync(&self.db, &context).await?;
                let repo: Arc<dyn Any + Send + Sync> = Arc::new(R::open(&self.db, &context));
                Ok::<_, Error>(repo)
            })
            .await?
            .clone();
        shared
            .downcast::<R>()
            .map_err(|_| Error::Validation("repository type mismatch".into()))
    }

    pub fn forget(&self, tenant: &str) {
        self.repos
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(_, owner), _| owner != tenant);
    }
}
