use unvs::web::prelude::*;

#[dto(output)]
pub struct HealthOutput {
    pub status: String,
    pub app: String,
    pub uptime_secs: u64,
    pub cache: String,
}
