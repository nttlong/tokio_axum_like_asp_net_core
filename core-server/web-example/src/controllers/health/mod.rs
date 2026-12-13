use crate::models::health::HealthOutput;
use crate::services::health_service::HealthService;
use unvs::web::prelude::*;

#[controller("/health")]
#[public]
pub struct HealthController {
    health: Arc<HealthService>,
}

#[routes]
impl HealthController {
    #[route(path = "/", methods = [GET])]
    pub async fn health(&self) -> HealthOutput {
        self.health.check().await
    }
}
