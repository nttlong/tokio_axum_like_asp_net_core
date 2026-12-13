use crate::models::health::HealthOutput;
use crate::services::health_service::HealthService;
use unvs::web::prelude::*;

pub struct HealthController {
    health: Arc<HealthService>,
}

#[route("/health")]
#[public]
impl HealthController {
    fn new(health: Arc<HealthService>) -> Self {
        Self { health }
    }

    #[api(path = "/", methods = [GET])]
    pub async fn health(&self) -> HealthOutput {
        self.health.check().await
    }
}
