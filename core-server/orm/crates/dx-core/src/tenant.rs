//! Backend-owned tenant routing. Schema identifiers never come from FE requests.
use crate::{Dialect, Error, Result, TenantContext};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaTenant {
    tenant_id: String,
    schema: String,
}
impl SchemaTenant {
    pub fn tenant_id(&self) -> &str {
        &self.tenant_id
    }
    pub fn schema(&self) -> &str {
        &self.schema
    }
}

/// Populate from trusted backend configuration, then resolve authenticated IDs.
/// Duplicate assignments fail, rather than silently changing an existing route.
#[derive(Default, Debug)]
pub struct TenantRegistry {
    schemas: BTreeMap<String, SchemaTenant>,
}
impl TenantRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register_schema(&mut self, tenant_id: &str, schema: &str) -> Result<()> {
        if tenant_id.trim().is_empty() || tenant_id.len() > 256 {
            return Err(Error::Validation("invalid tenant ID".into()));
        }
        let bytes = schema.as_bytes();
        if bytes.is_empty()
            || bytes.len() > 63
            || !bytes[0].is_ascii_lowercase()
            || !bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
            || schema.starts_with("pg_")
            || schema.starts_with("db_")
            || [
                "public",
                "dbo",
                "sys",
                "guest",
                "information_schema",
                "main",
                "temp",
            ]
            .contains(&schema)
        {
            return Err(Error::Validation(
                "schema must be a dedicated lowercase ASCII identifier (max 63 bytes)".into(),
            ));
        }
        if self.schemas.contains_key(tenant_id) || self.schemas.values().any(|s| s.schema == schema)
        {
            return Err(Error::Validation(
                "duplicate tenant or schema assignment".into(),
            ));
        }
        self.schemas.insert(
            tenant_id.into(),
            SchemaTenant {
                tenant_id: tenant_id.into(),
                schema: schema.into(),
            },
        );
        Ok(())
    }
    pub fn resolve(&self, authenticated_tenant_id: &str) -> Result<TenantContext> {
        self.schemas
            .get(authenticated_tenant_id)
            .cloned()
            .map(TenantContext::Schema)
            .ok_or_else(|| Error::Denied("unknown tenant".into()))
    }
}

pub fn schema_name(tenant: &TenantContext, d: Dialect) -> Result<Option<&str>> {
    match tenant {
        TenantContext::Schema(t) => {
            if d == Dialect::Sqlite {
                return Err(Error::Unsupported(
                    "SQLite has no schema tenant mode; use field or isolated database mode".into(),
                ));
            }
            Ok(Some(t.schema()))
        }
        _ => Ok(None),
    }
}

/// Qualifies one logical table; never accepts a dotted SQL path as a schema slot.
pub fn tenant_table(d: Dialect, table: &str, tenant: &TenantContext) -> Result<String> {
    if let Some(schema) = schema_name(tenant, d)? {
        if table.starts_with('#') {
            return Err(Error::Unsupported(
                "temporary table cannot be schema routed".into(),
            ));
        }
        Ok(format!("{}.{}", d.quote(schema), d.quote(table)))
    } else {
        Ok(d.quote(table))
    }
}
