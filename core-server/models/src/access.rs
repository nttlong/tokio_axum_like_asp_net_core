use crate::tables::*;
use dx::TenantContext;
use dx::sqlite::{Database, SyncMode};
use std::collections::BTreeSet;

const GLOBAL: TenantContext = TenantContext::Global;

pub async fn sync_tables(db: &dx::Db) -> dx::Result<()> {
    db.sync::<SysUser>().await?;
    db.sync::<SysRole>().await?;
    db.sync::<SysUserRole>().await?;
    db.sync::<SysView>().await?;
    db.sync::<SysApi>().await?;
    db.sync::<SysViewApi>().await?;
    db.sync::<SysRoleView>().await?;
    db.sync::<SysRoleViewReaderScope>().await
}

pub fn sync_all(db: &mut Database) -> dx::Result<()> {
    db.sync::<SysUser>(SyncMode::Additive)?;
    db.sync::<SysRole>(SyncMode::Additive)?;
    db.sync::<SysUserRole>(SyncMode::Additive)?;
    db.sync::<SysView>(SyncMode::Additive)?;
    db.sync::<SysApi>(SyncMode::Additive)?;
    db.sync::<SysViewApi>(SyncMode::Additive)?;
    db.sync::<SysRoleView>(SyncMode::Additive)?;
    db.sync::<SysRoleViewReaderScope>(SyncMode::Additive)?;
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewAccess {
    pub read: bool,
    pub write: bool,
    pub insert: bool,
    pub custom: bool,
    pub privileges: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldScope {
    All,
    Only(BTreeSet<String>),
}

impl FieldScope {
    pub fn allows(&self, field: &str) -> bool {
        match self {
            FieldScope::All => true,
            FieldScope::Only(fields) => fields.contains(field),
        }
    }

    fn merge(self, other: FieldScope) -> FieldScope {
        match (self, other) {
            (FieldScope::Only(mut a), FieldScope::Only(b)) => {
                a.extend(b);
                FieldScope::Only(a)
            }
            _ => FieldScope::All,
        }
    }
}

pub fn split_list(text: &str) -> BTreeSet<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn role_views(db: &Database, user_id: i64, view_code: &str) -> dx::Result<Vec<SysRoleView>> {
    let Some(view) = db.first(
        &SysView::query().r#where(SysView::COL.code.eq(view_code)),
        &GLOBAL,
    )?
    else {
        return Ok(Vec::new());
    };
    let role_ids: Vec<i64> = db
        .select(
            &SysUserRole::query().r#where(SysUserRole::COL.user_id.eq(user_id)),
            &GLOBAL,
        )?
        .into_iter()
        .map(|r| r.role_id)
        .collect();
    if role_ids.is_empty() {
        return Ok(Vec::new());
    }
    db.select(
        &SysRoleView::query().r#where(
            SysRoleView::COL
                .view_id
                .eq(view.id)
                .and(SysRoleView::COL.role_id.is_in(role_ids)),
        ),
        &GLOBAL,
    )
}

pub fn view_access(db: &Database, user_id: i64, view_code: &str) -> dx::Result<ViewAccess> {
    let mut access = ViewAccess::default();
    for rv in role_views(db, user_id, view_code)? {
        access.read |= rv.is_read;
        access.write |= rv.is_write;
        access.insert |= rv.is_insert;
        access.custom |= rv.is_custom;
        if rv.is_custom
            && let Some(names) = &rv.privileges_name
        {
            access.privileges.extend(split_list(names));
        }
    }
    Ok(access)
}

pub fn readable_fields(
    db: &Database,
    user_id: i64,
    view_code: &str,
    api_code: &str,
) -> dx::Result<Option<FieldScope>> {
    let readers: Vec<SysRoleView> = role_views(db, user_id, view_code)?
        .into_iter()
        .filter(|rv| rv.is_read)
        .collect();
    let Some(first) = readers.first() else {
        return Ok(None);
    };
    let Some(api) = db.first(
        &SysApi::query().r#where(SysApi::COL.code.eq(api_code)),
        &GLOBAL,
    )?
    else {
        return Ok(None);
    };
    let Some(view_api) = db.first(
        &SysViewApi::query().r#where(
            SysViewApi::COL
                .view_id
                .eq(first.view_id)
                .and(SysViewApi::COL.api_id.eq(api.id)),
        ),
        &GLOBAL,
    )?
    else {
        return Ok(None);
    };
    let default = match &view_api.fields {
        Some(fields) => FieldScope::Only(split_list(fields)),
        None => FieldScope::All,
    };
    let mut result: Option<FieldScope> = None;
    for rv in &readers {
        let scope = db.first(
            &SysRoleViewReaderScope::query().r#where(
                SysRoleViewReaderScope::COL
                    .role_view_id
                    .eq(rv.id)
                    .and(SysRoleViewReaderScope::COL.view_api_id.eq(view_api.id)),
            ),
            &GLOBAL,
        )?;
        let fields = match scope {
            Some(scope) => FieldScope::Only(split_list(&scope.fields)),
            None => default.clone(),
        };
        result = Some(match result {
            Some(current) => current.merge(fields),
            None => fields,
        });
    }
    Ok(result)
}
