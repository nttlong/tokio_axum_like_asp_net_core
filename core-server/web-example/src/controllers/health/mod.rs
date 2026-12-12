use unvs::web::prelude::*;

#[dto(output)]
pub struct HealthOutput {
    pub status: String,
}

#[controller("/health")]
#[public]
pub struct HealthController;

#[routes]
impl HealthController {
    #[route(path = "/", methods = [GET])]
    pub async fn health(&self) -> HealthOutput {
        HealthOutput {
            status: "ok".to_owned(),
        }
    }
}
