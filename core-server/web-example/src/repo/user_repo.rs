use models::SysUser;
use unvs::commons::Db;
use unvs::commons::dx::Result;
use unvs::web::prelude::*;

#[injectable]
pub struct UserRepo {
    db: Arc<Db>,
}

impl UserRepo {
    pub async fn find_by_username(&self, username: &str) -> Result<Option<SysUser>> {
        self.db
            .first(SysUser::query().r#where(SysUser::COL.username.eq(username)))
            .await
    }

    pub async fn active(&self) -> Result<Vec<SysUser>> {
        self.db
            .select(SysUser::query().r#where(SysUser::COL.is_active.eq(true)))
            .await
    }
}
