use crate::di::{BoxError, GraphBuilder};
pub use dx::{Db, DbOptions, Provider, Session};
use serde::{Deserialize, Deserializer};
use std::sync::Arc;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DbSettings {
    #[serde(default, deserialize_with = "text")]
    pub url: Option<String>,
    #[serde(default, alias = "type")]
    pub provider: Option<String>,
    #[serde(default, alias = "host", deserialize_with = "text")]
    pub server: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default, alias = "user", deserialize_with = "text")]
    pub username: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub password: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub database: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub path: Option<String>,
    #[serde(default)]
    pub pool: Option<usize>,
}

impl DbSettings {
    pub fn options(&self) -> DbOptions {
        DbOptions {
            url: self.url.clone(),
            provider: self.provider.clone(),
            server: self.server.clone(),
            port: self.port,
            username: self.username.clone(),
            password: self.password.clone(),
            database: self.database.clone(),
            path: self.path.clone(),
            pool: self.pool,
        }
    }

    pub async fn connect(&self) -> Result<Db, BoxError> {
        Ok(Db::open(&self.options()).await?)
    }
}

impl GraphBuilder {
    pub fn use_db(&mut self, url: impl Into<String>) -> &mut Self {
        let url = url.into();
        self.async_factory::<Db, (), BoxError, _>(move |()| {
            let url = url.clone();
            async move { Ok(Db::connect(&url).await?) }
        })
    }

    pub fn use_db_settings(&mut self, settings: DbSettings) -> &mut Self {
        let settings = Arc::new(settings);
        self.async_factory::<Db, (), BoxError, _>(move |()| {
            let settings = Arc::clone(&settings);
            async move { settings.connect().await }
        })
    }

    #[cfg(feature = "config")]
    pub fn use_db_from_config(&mut self, path: &str) -> &mut Self {
        let path = path.to_string();
        self.async_factory::<Db, (Arc<crate::config::Config>,), BoxError, _>(move |(config,)| {
            let settings = config.get::<DbSettings>(&path);
            async move { settings?.connect().await }
        })
    }
}

fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Scalar {
        Text(String),
        Int(i64),
        Float(f64),
        Bool(bool),
    }
    Ok(Option::<Scalar>::deserialize(deserializer)?.map(|value| match value {
        Scalar::Text(value) => value,
        Scalar::Int(value) => value.to_string(),
        Scalar::Float(value) => value.to_string(),
        Scalar::Bool(value) => value.to_string(),
    }))
}
