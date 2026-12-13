use models::SysUser;
use unvs::web::prelude::*;

#[dto(output)]
pub struct UserOutput {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
}

#[dto(output)]
pub struct UserList {
    pub items: Vec<UserOutput>,
}

impl From<SysUser> for UserOutput {
    fn from(user: SysUser) -> Self {
        Self {
            id: user.id,
            username: user.username,
            display_name: user.display_name,
            email: user.email,
        }
    }
}
