use crate::services::health_service::HealthService;
use unvs::commons::Db;
use unvs::web::ConfigError;
use unvs::web::prelude::*;

pub fn establish(server: &mut Server) -> Result<(), ConfigError> {
    server.use_config(Config::locate("config.yaml")?);
    server.use_cache_from_config("cache");
    server.use_db_from_config("db");
    server.on_start(|db: Arc<Db>| async move { models::sync_tables(&db).await });
    server.provide::<HealthService>();
    Ok(())
}
