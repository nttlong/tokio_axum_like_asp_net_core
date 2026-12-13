use dx::DxModel;

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_users")]
pub struct SysUser {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(length = 100, unique)]
    pub username: String,
    #[dx(length = 200)]
    pub display_name: String,
    #[dx(length = 200)]
    pub email: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_roles")]
pub struct SysRole {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(length = 100, unique)]
    pub code: String,
    #[dx(length = 200)]
    pub name: String,
    #[dx(length = 500)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_user_roles")]
pub struct SysUserRole {
    #[dx(
        primary_key,
        fk(table = "sys_users", column = "id", on_delete = "CASCADE")
    )]
    pub user_id: i64,
    #[dx(
        primary_key,
        fk(table = "sys_roles", column = "id", on_delete = "CASCADE")
    )]
    pub role_id: i64,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_views")]
pub struct SysView {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(length = 100, unique)]
    pub code: String,
    #[dx(length = 200)]
    pub name: String,
    #[dx(length = 500)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_apis")]
pub struct SysApi {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(length = 150, unique)]
    pub code: String,
    #[dx(length = 10)]
    pub method: String,
    #[dx(length = 300)]
    pub path: String,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_view_apis")]
pub struct SysViewApi {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(index, fk(table = "sys_views", column = "id", on_delete = "CASCADE"))]
    pub view_id: i64,
    #[dx(index, fk(table = "sys_apis", column = "id", on_delete = "CASCADE"))]
    pub api_id: i64,
    #[dx(length = 2000)]
    pub fields: Option<String>,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_role_views")]
pub struct SysRoleView {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(index, fk(table = "sys_roles", column = "id", on_delete = "CASCADE"))]
    pub role_id: i64,
    #[dx(index, fk(table = "sys_views", column = "id", on_delete = "CASCADE"))]
    pub view_id: i64,
    pub is_read: bool,
    pub is_write: bool,
    pub is_insert: bool,
    pub is_custom: bool,
    #[dx(length = 500)]
    pub privileges_name: Option<String>,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "sys_role_view_reader_scopes")]
pub struct SysRoleViewReaderScope {
    #[dx(primary_key, generated)]
    pub id: i64,
    #[dx(
        index,
        fk(table = "sys_role_views", column = "id", on_delete = "CASCADE")
    )]
    pub role_view_id: i64,
    #[dx(
        index,
        fk(table = "sys_view_apis", column = "id", on_delete = "CASCADE")
    )]
    pub view_api_id: i64,
    #[dx(length = 2000)]
    pub fields: String,
}
