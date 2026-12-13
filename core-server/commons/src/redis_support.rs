use crate::di::BoxError;
use redis::aio::ConnectionManager;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) async fn connect(url: &str) -> Result<(redis::Client, ConnectionManager), BoxError> {
    let client = redis::Client::open(url)?;
    match tokio::time::timeout(CONNECT_TIMEOUT, client.get_multiplexed_async_connection()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => return Err(format!("cannot connect to redis at {url}: {error}").into()),
        Err(_) => return Err(format!("cannot connect to redis at {url}: timed out").into()),
    }
    let manager = ConnectionManager::new(client.clone()).await?;
    Ok((client, manager))
}
