use crate::server::auth::AuthSettings;
use unvs::web::prelude::*;

pub struct AuthController {
    pub(super) settings: Arc<AuthSettings>,
}
