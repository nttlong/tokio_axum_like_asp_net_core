use super::Cache;
use crate::di::{BoxError, BoxFuture};
use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use std::time::Duration;

#[derive(Clone)]
pub struct RedisCache {
    connection: ConnectionManager,
}

impl RedisCache {
    pub async fn connect(url: &str) -> Result<Self, BoxError> {
        let (_, connection) = crate::redis_support::connect(url).await?;
        Ok(Self { connection })
    }

    pub fn from_connection(connection: ConnectionManager) -> Self {
        Self { connection }
    }
}

impl Cache for RedisCache {
    fn get_bytes<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>, BoxError>> {
        let mut connection = self.connection.clone();
        Box::pin(async move { Ok(connection.get::<_, Option<Vec<u8>>>(key).await?) })
    }

    fn set_bytes<'a>(
        &'a self,
        key: &'a str,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>> {
        let mut connection = self.connection.clone();
        Box::pin(async move {
            match ttl {
                Some(ttl) => {
                    let millis = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1);
                    connection.pset_ex::<_, _, ()>(key, value, millis).await?
                }
                None => connection.set::<_, _, ()>(key, value).await?,
            }
            Ok(())
        })
    }

    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, BoxError>> {
        let mut connection = self.connection.clone();
        Box::pin(async move { Ok(connection.del::<_, usize>(key).await? > 0) })
    }
}
