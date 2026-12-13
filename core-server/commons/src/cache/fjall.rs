use super::Cache;
use crate::di::{BoxError, BoxFuture};
use fjall::{Database, Keyspace, KeyspaceCreateOptions, PersistMode};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEYSPACE: &str = "cache";
const HEADER: usize = 8;

pub struct FjallCache {
    database: Database,
    items: Keyspace,
}

impl FjallCache {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, BoxError> {
        let database = Database::builder(path.as_ref()).open()?;
        let items = database.keyspace(KEYSPACE, KeyspaceCreateOptions::default)?;
        Ok(Self { database, items })
    }

    pub fn persist(&self) -> Result<(), BoxError> {
        self.database.persist(PersistMode::SyncAll)?;
        Ok(())
    }

    fn now_millis() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }

    fn encode(value: &[u8], ttl: Option<Duration>) -> Vec<u8> {
        let expires = ttl.map_or(0, |ttl| {
            Self::now_millis().saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1))
        });
        let mut out = Vec::with_capacity(HEADER + value.len());
        out.extend_from_slice(&expires.to_be_bytes());
        out.extend_from_slice(value);
        out
    }

    fn decode(raw: &[u8]) -> Option<&[u8]> {
        let (header, value) = raw.split_at_checked(HEADER)?;
        let expires = u64::from_be_bytes(header.try_into().ok()?);
        (expires == 0 || expires > Self::now_millis()).then_some(value)
    }

    fn read(&self, key: &str) -> Result<Option<Vec<u8>>, BoxError> {
        let Some(raw) = self.items.get(key)? else {
            return Ok(None);
        };
        match Self::decode(&raw) {
            Some(value) => Ok(Some(value.to_vec())),
            None => {
                self.items.remove(key)?;
                Ok(None)
            }
        }
    }
}

impl Cache for FjallCache {
    fn get_bytes<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>, BoxError>> {
        let result = self.read(key);
        Box::pin(async move { result })
    }

    fn set_bytes<'a>(
        &'a self,
        key: &'a str,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> BoxFuture<'a, Result<(), BoxError>> {
        let result = self
            .items
            .insert(key, Self::encode(&value, ttl))
            .map_err(BoxError::from);
        Box::pin(async move { result })
    }

    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<bool, BoxError>> {
        let result = self.read(key).and_then(|existing| {
            self.items.remove(key)?;
            Ok(existing.is_some())
        });
        Box::pin(async move { result })
    }
}
