use crate::models::user::{UserList, UserOutput};
use crate::repo::user_repo::UserRepo;
use unvs::web::prelude::*;

pub struct UsersController {
    users: Arc<UserRepo>,
}

#[route("/users")]
impl UsersController {
    fn new(users: Arc<UserRepo>) -> Self {
        Self { users }
    }

    #[api(path = "/", methods = [GET])]
    pub async fn list(&self) -> Result<UserList, AppError> {
        let users = self.users.active().await.map_err(AppError::internal)?;
        Ok(UserList {
            items: users.into_iter().map(UserOutput::from).collect(),
        })
    }

    #[api(path = "/{username}", methods = [GET])]
    pub async fn get(&self, username: String) -> Result<UserOutput, AppError> {
        self.users
            .find_by_username(&username)
            .await
            .map_err(AppError::internal)?
            .map(UserOutput::from)
            .ok_or_else(|| AppError::not_found(format!("user `{username}` not found")))
    }
}
