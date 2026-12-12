use super::controller::HelloController;
use crate::server::auth::UserClaim;
use crate::{HelloInput, HelloOutput};
use unvs::web::prelude::*;

#[routes]
impl HelloController {
    /// Say hello
    #[route(path = "/hello", methods = [GET])]
    pub async fn hello(&self, input: HelloInput, user: Claims<UserClaim>) -> HelloOutput {
        HelloOutput {
            message: format!("Hello {}, from {} ({})", input.name, user.username, user.role),
        }
    }

    /// No token needed
    #[route(path = "/ping", methods = [GET])]
    #[public]
    pub async fn ping(&self) -> &'static str {
        "pong"
    }
}
