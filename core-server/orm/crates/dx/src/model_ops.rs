//! Dialect-aware bound model statements; no runtime query parser.
use crate::*;
fn checked<M: Record>(item: &M, tenant: &TenantContext) -> Result<Vec<Value>> {
    let mut values = item.values();
    let m = &M::META;
    if values.len() != m.columns.len() {
        return Err(Error::Validation("record shape".into()));
    }
    enforce(m, &mut values, tenant)?;
    for (c, v) in m.columns.iter().zip(&values) {
        if !v.matches(c.ty, c.nullable) {
            return Err(Error::Validation(format!("invalid column {}", c.field)));
        }
        if let (Some(n), Value::Text(s)) = (c.length, v)
            && s.chars().count() > n
        {
            let mut db_err = DbError::new(
                DbErrorType::LimitFieldSize,
                format!("field {} exceeds maximum length {}", c.field, n),
            );
            db_err.struct_name = Some(m.name.to_string());
            db_err.table = Some(m.table.to_string());
            db_err.db_cols.push(c.name.to_string());
            db_err.fields.push(c.field.to_string());
            return Err(Error::db(db_err));
        }
    }
    Ok(values)
}
fn enforce(m: &ModelMeta, values: &mut [Value], tenant: &TenantContext) -> Result<()> {
    match tenant {
        TenantContext::Field(v) => {
            let (i, c) = m
                .columns
                .iter()
                .enumerate()
                .find(|(_, c)| c.tenant)
                .ok_or_else(|| Error::Denied("missing model tenant key".into()))?;
            if !v.matches(c.ty, false) {
                return Err(Error::Validation("tenant type".into()));
            }
            values[i] = v.clone();
        }
        TenantContext::Schema(_) => {}
        TenantContext::Database { id } if !id.is_empty() => {}
        TenantContext::Global if !m.columns.iter().any(|c| c.tenant) => {}
        _ => return Err(Error::Denied("tenant context required".into())),
    }
    Ok(())
}
pub fn insert<M: Record>(item: &M, d: Dialect, tenant: &TenantContext) -> Result<Command> {
    insert_with_norm(item, d, tenant, true)
}
/// Builds a standard `INSERT` statement without synthetic `__dx_norm_*` shadow columns
/// (for pre-existing external/Go-migrated schemas that use native `citext`/collations).
pub fn insert_plain<M: Record>(item: &M, d: Dialect, tenant: &TenantContext) -> Result<Command> {
    insert_with_norm(item, d, tenant, false)
}
fn insert_with_norm<M: Record>(
    item: &M,
    d: Dialect,
    tenant: &TenantContext,
    include_norm: bool,
) -> Result<Command> {
    let m = &M::META;
    let values = checked(item, tenant)?;
    let mut bind = Vec::new();
    let mut names = Vec::new();
    let mut ps = Vec::new();
    for (c, v) in m.columns.iter().zip(values) {
        if !c.generated {
            names.push(d.quote(c.name));
            bind.push(if c.version { Value::I64(0) } else { v });
            ps.push(d.parameter(bind.len()));
        }
    }
    if include_norm {
        let values = checked(item, tenant)?;
        for (c, v) in m.columns.iter().zip(values) {
            if c.ty == DataType::Text {
                names.push(d.quote(&format!("__dx_norm_{}", c.name)));
                bind.push(match v {
                    Value::Text(s) => Value::Text(normalize(&s)),
                    _ => Value::Null,
                });
                ps.push(d.parameter(bind.len()));
            }
        }
    }
    let generated = m.columns.iter().find(|c| c.generated);
    let output = if let (Some(c), Dialect::Mssql) = (generated, d) {
        format!(" OUTPUT INSERTED.{}", d.quote(c.name))
    } else {
        String::new()
    };
    let mut sql = if names.is_empty() {
        format!(
            "INSERT INTO {}{output} DEFAULT VALUES",
            tenant_table(d, m.table, tenant)?
        )
    } else {
        format!(
            "INSERT INTO {} ({}){output} VALUES ({})",
            tenant_table(d, m.table, tenant)?,
            names.join(", "),
            ps.join(", ")
        )
    };
    if let Some(c) = generated
        && d != Dialect::Mssql
    {
        sql.push_str(&format!(" RETURNING {}", d.quote(c.name)));
    }
    Ok(Command::scoped(sql, bind, d, tenant))
}
pub fn update<M: Record>(
    item: &M,
    d: Dialect,
    tenant: &TenantContext,
    expected: Option<i64>,
) -> Result<Command> {
    let m = &M::META;
    let values = checked(item, tenant)?;
    let version = m.columns.iter().find(|c| c.version);
    if version.is_some() != expected.is_some() {
        return Err(Error::Validation(
            "expected version required exactly for versioned model".into(),
        ));
    }
    let mut bind = Vec::new();
    let mut sets = Vec::new();
    let mut predicates = Vec::new();
    for (c, v) in m.columns.iter().zip(&values) {
        if !c.primary && !c.tenant && !c.version {
            bind.push(v.clone());
            sets.push(format!("{} = {}", d.quote(c.name), d.parameter(bind.len())));
        }
    }
    for (c, v) in m.columns.iter().zip(&values) {
        if c.ty == DataType::Text && !c.primary && !c.tenant {
            bind.push(match v {
                Value::Text(s) => Value::Text(normalize(s)),
                _ => Value::Null,
            });
            sets.push(format!(
                "{} = {}",
                d.quote(&format!("__dx_norm_{}", c.name)),
                d.parameter(bind.len())
            ));
        }
    }
    if let Some(v) = version {
        sets.push(format!("{} = {} + 1", d.quote(v.name), d.quote(v.name)));
    }
    if sets.is_empty() {
        return Err(Error::Validation("no writable fields".into()));
    }
    for (c, v) in m.columns.iter().zip(&values) {
        if c.primary || c.tenant {
            bind.push(v.clone());
            predicates.push(format!("{} = {}", d.quote(c.name), d.parameter(bind.len())));
        }
    }
    if let (Some(v), Some(e)) = (version, expected) {
        bind.push(Value::I64(e));
        predicates.push(format!("{} = {}", d.quote(v.name), d.parameter(bind.len())));
    }
    Ok(Command::scoped(
        format!(
            "UPDATE {} SET {} WHERE {}",
            tenant_table(d, m.table, tenant)?,
            sets.join(", "),
            predicates.join(" AND ")
        ),
        bind,
        d,
        tenant,
    ))
}
pub fn delete<M: Record>(item: &M, d: Dialect, tenant: &TenantContext) -> Result<Command> {
    let m = &M::META;
    let values = checked(item, tenant)?;
    let mut bind = Vec::new();
    let mut predicates = Vec::new();
    for (c, v) in m.columns.iter().zip(values) {
        if c.primary || c.tenant {
            bind.push(v);
            predicates.push(format!("{} = {}", d.quote(c.name), d.parameter(bind.len())));
        }
    }
    Ok(Command::scoped(
        format!(
            "DELETE FROM {} WHERE {}",
            tenant_table(d, m.table, tenant)?,
            predicates.join(" AND ")
        ),
        bind,
        d,
        tenant,
    ))
}
