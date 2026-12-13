//! DX Rust build-first ORM. See IMPLEMENTATION-STATUS.md before adoption.
pub use dx_core::*;
pub use dx_macros::{DxModel, DxRepo, dx_query};
#[cfg(any(feature = "sqlite", feature = "servers"))]
pub mod db;
#[cfg(any(feature = "sqlite", feature = "servers"))]
pub use db::{Db, DbOptions, Provider, Session};
#[cfg(any(feature = "sqlite", feature = "servers"))]
pub mod repo;
#[cfg(any(feature = "sqlite", feature = "servers"))]
pub use repo::{Query, Records, Repo, Tenancy, Tenants};
pub mod model_ops;
pub mod schema;
pub mod tenant_session;
pub use tenant_session::{TenantDriver, TenantSession};
#[cfg(feature = "servers")]
pub mod servers;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod prelude {
    pub use crate::{DxModel, Model, Record, Result, Value, dx_query};
}

#[cfg(feature = "syntax")]
pub mod syntax;
