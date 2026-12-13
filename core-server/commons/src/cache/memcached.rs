use super::Cache;
use crate::di::{BoxError, BoxFuture};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

const MAX_KEY: usize = 250;
const RELATIVE_LIMIT: u64 = 60 * 60 * 24 * 30;

pub struct MemcachedCache {
    address: String,
    connection: Mutex<Option<BufReader<TcpStream>>>,
}

impl MemcachedCache {
    pub async fn connect(url: &str) -> Result<Self, BoxError> {
        let address = url
            .strip_prefix("memcache://")
            .or_else(|| url.strip_prefix("memcached://"))
            .or_else(|| url.strip_prefix("tcp://"))
            .unwrap_or(url)
            .trim_end_matches('/')
            .to_string();
        let stream = TcpStream::connect(&address).await?;
        Ok(Self {
            address,
            connection: Mutex::new(Some(BufReader::new(stream))),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    fn check_key(key: &str) -> Result<(), BoxError> {
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(format!("memcached key must be 1..={MAX_KEY} bytes, got {}", key.len()).into());
        }
        if key.bytes().any(|b| b <= b' ' || b == 0x7f) {
            return Err(format!("memcached key `{key}` contains whitespace or control characters").into());
        }
        Ok(())
    }

    fn expiry(ttl: Option<Duration>) -> u64 {
        match ttl {
            None => 0,
            Some(ttl) => {
                let secs = ttl.as_secs().max(1);
                if secs <= RELATIVE_LIMIT {
                    secs
                } else {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |now| now.as_secs())
                        .saturating_add(secs)
                }
            }
        }
    }

    async fn run<T>(
        &self,
        request: Vec<u8>,
        read: impl AsyncFnOnce(&mut BufReader<TcpStream>) -> Result<T, BoxError>,
    ) -> Result<T, BoxError> {
        let mut slot = self.connection.lock().await;
        if slot.is_none() {
            *slot = Some(BufReader::new(TcpStream::connect(&self.address).await?));
        }
        let Some(connection) = slot.as_mut() else {
            return Err("memcached connection unavailable".into());
        };
        let outcome = async {
            connection.get_mut().write_all(&request).await?;
            read(connection).await
        }
        .await;
        if outcome.is_err() {
            *slot = None;
        }
        outcome
    }
}

async fn read_line(connection: &mut BufReader<TcpStream>) -> Result<String, BoxError> {
    let mut line = String::new();
    if connection.read_line(&mut line).await? == 0 {
        return Err("memcached closed the connection".into());
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn server_error(line: &str) -> BoxError {
    format!("memcached replied `{line}`").into()
}

impl Cache for MemcachedCache {
    fn get_bytes<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>, BoxError>> {
        Box::pin(async move {
            Self::check_key(key)?;
            self.run(format!("get {key}\r\n").into_bytes(), async |connection| {
                let header = read_line(connection).await?;
                if header == "END" {
                    return Ok(None);
                }
                let mut parts = header.split(' ');
                let (Some("VALUE"), Some(_), Some(_), Some(size)) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                else {
                    return Err(server_error(&header));
                };
                let size: usize = size.parse().map_err(|_| server_error(&header))?;
                let mut data = vec![0; size + 2];
                connection.read_exact(&mut data).await?;
                data.truncate(size);
                let end = read_line(connection).await?;
                if end != "END" {
                    return Err(server_error(&end));
                }
                Ok(Some(data))
            })
            .await
        })
    }

    fn set_bytes<'a>(
        &'a self,
        key: &'a str,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(async move {
            Self::check_key(key)?;
            let mut request =
                format!("set {key} 0 {} {}\r\n", Self::expiry(ttl), value.len()).into_bytes();
            request.extend_from_slice(&value);
            request.extend_from_slice(b"\r\n");
            self.run(request, async |connection| {
                let reply = read_line(connection).await?;
                if reply == "STORED" {
                    Ok(())
                } else {
                    Err(server_error(&reply))
                }
            })
            .await
        })
    }

    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, BoxError>> {
        Box::pin(async move {
            Self::check_key(key)?;
            self.run(format!("delete {key}\r\n").into_bytes(), async |connection| {
                match read_line(connection).await?.as_str() {
                    "DELETED" => Ok(true),
                    "NOT_FOUND" => Ok(false),
                    other => Err(server_error(other)),
                }
            })
            .await
        })
    }
}
