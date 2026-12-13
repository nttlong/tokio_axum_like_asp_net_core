use crate::server::auth::AuthSettings;
use unvs::web::prelude::*;

#[controller("/auth")]
pub struct AuthController {
    #[config("auth")]
    pub(super) settings: Arc<AuthSettings>,
}
