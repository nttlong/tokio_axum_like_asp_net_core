use crate::services::health_service::HealthService;
use unvs::web::prelude::*;
use unvs::web::ConfigError;

pub fn establish(server: &mut Server) -> Result<(), ConfigError> {
    server.use_config(Config::locate("config.yaml")?);
    server.use_cache_from_config("cache");
    server.provide::<HealthService>();
    Ok(())
}
