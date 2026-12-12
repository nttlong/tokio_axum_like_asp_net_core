//! A tenant-bound facade over explicit server connections. No session search_path changes.
use crate::*;
use std::collections::BTreeMap;

pub trait TenantDriver: Sized {
    fn dialect(&self) -> Dialect;
    fn query_command(&mut self, command: &Command) -> Result<Vec<BTreeMap<String, Value>>>;
    fn execute_command(&mut self, command: &Command) -> Result<u64>;
    fn sync_model<M: Model>(&mut self, tenant: &TenantContext) -> Result<schema::Plan>;
    fn tenant_transaction<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T>;
}

pub struct TenantSession<'a, D: TenantDriver> {
    driver: &'a mut D,
    tenant: TenantContext,
}
impl<'a, D: TenantDriver> TenantSession<'a, D> {
    pub fn new(driver: &'a mut D, tenant: &TenantContext) -> Result<Self> {
        schema_name(tenant, driver.dialect())?;
        if !matches!(tenant, TenantContext::Schema(_) | TenantContext::Field(_)) {
            return Err(Error::Denied(
                "tenant session requires resolved schema or field context".into(),
            ));
        }
        Ok(Self {
            driver,
            tenant: tenant.clone(),
        })
    }
    pub fn context(&self) -> &TenantContext {
        &self.tenant
    }
    pub fn prepare(
        &self,
        query: &CompiledQuery,
        bindings: &[(&str, Value)],
        request: &Request,
        policy: &dyn Policy,
    ) -> Result<Command> {
        query.prepare(
            self.driver.dialect(),
            bindings,
            &self.tenant,
            request,
            policy,
        )
    }
    #[cfg(feature = "syntax")]
    pub fn prepare_syntax(
        &self,
        query: &crate::syntax::CompiledSyntax,
        bindings: &[(&str, Value)],
        request: &Request,
        policy: &dyn Policy,
    ) -> Result<Command> {
        query.prepare(
            self.driver.dialect(),
            bindings,
            &self.tenant,
            request,
            policy,
        )
    }
    fn check(&self, command: &Command) -> Result<()> {
        if command.tenant_context() != Some(&self.tenant)
            || command.dialect() != Some(self.driver.dialect())
        {
            return Err(Error::Denied(
                "command belongs to a different tenant/dialect or is unscoped raw SQL".into(),
            ));
        }
        Ok(())
    }
    pub fn query(&mut self, command: &Command) -> Result<Vec<BTreeMap<String, Value>>> {
        self.check(command)?;
        self.driver.query_command(command)
    }
    pub fn execute(&mut self, command: &Command) -> Result<u64> {
        self.check(command)?;
        self.driver.execute_command(command)
    }
    /// Explicit privileged provisioning: callers must authorize schema changes in the host.
    pub fn sync<M: Model>(&mut self) -> Result<schema::Plan> {
        self.driver.sync_model::<M>(&self.tenant)
    }
    pub fn insert<M: Record>(&mut self, record: &M) -> Result<u64> {
        let c = model_ops::insert(record, self.driver.dialect(), &self.tenant)?;
        self.execute(&c)
    }
    pub fn update<M: Record>(&mut self, record: &M, expected_version: Option<i64>) -> Result<u64> {
        let c = model_ops::update(
            record,
            self.driver.dialect(),
            &self.tenant,
            expected_version,
        )?;
        self.execute(&c)
    }
    pub fn delete<M: Record>(&mut self, record: &M) -> Result<u64> {
        let c = model_ops::delete(record, self.driver.dialect(), &self.tenant)?;
        self.execute(&c)
    }
    pub fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut TenantSession<'_, D>) -> Result<T>,
    ) -> Result<T> {
        let tenant = self.tenant.clone();
        self.driver
            .tenant_transaction(|driver| f(&mut TenantSession { driver, tenant }))
    }
}

#[cfg(feature = "servers")]
macro_rules! tenant_driver {
    ($driver:ty, $dialect:expr) => {
        impl TenantDriver for $driver {
            fn dialect(&self) -> Dialect {
                $dialect
            }
            fn query_command(&mut self, c: &Command) -> Result<Vec<BTreeMap<String, Value>>> {
                self.query(c)
            }
            fn execute_command(&mut self, c: &Command) -> Result<u64> {
                self.execute(c)
            }
            fn sync_model<M: Model>(&mut self, tenant: &TenantContext) -> Result<schema::Plan> {
                self.sync_in::<M>(tenant)
            }
            fn tenant_transaction<T>(
                &mut self,
                f: impl FnOnce(&mut Self) -> Result<T>,
            ) -> Result<T> {
                self.transaction(f)
            }
        }
        impl $driver {
            pub fn tenant<'a>(
                &'a mut self,
                context: &TenantContext,
            ) -> Result<TenantSession<'a, Self>> {
                TenantSession::new(self, context)
            }
        }
    };
}
#[cfg(feature = "servers")]
tenant_driver!(crate::servers::Postgres, Dialect::Postgres);
#[cfg(feature = "servers")]
tenant_driver!(crate::servers::Mssql, Dialect::Mssql);
