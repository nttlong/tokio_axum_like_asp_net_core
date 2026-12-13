use serde::{Deserialize, Serialize};
use std::sync::Arc;
use unvs_commons::{BoxError, Cache, CacheExt, Config, di, injectable};

#[derive(Deserialize)]
struct AppConfigInfo {
    bind: String,
    port: u16,
}

#[derive(Serialize, Deserialize, Debug)]
struct User {
    id: u64,
    name: String,
}

struct DbService {
    url: String,
}

#[injectable(crate = unvs_commons)]
impl DbService {
    fn new(cfg: Arc<Config<AppConfigInfo>>) -> Self {
        Self {
            url: format!("{}:{}", cfg.bind, cfg.port),
        }
    }

    fn find_user(&self, id: u64) -> User {
        User {
            id,
            name: format!("user-{id} from {}", self.url),
        }
    }
}

#[injectable(crate = unvs_commons)]
struct AppContainer {
    cfg: Arc<Config<AppConfigInfo>>,
    db_service: Arc<DbService>,
    cache: Arc<dyn Cache>,
}

async fn demo() -> Result<(), BoxError> {
    let app = di::wire::<AppContainer>().await?;

    println!("cfg.port = {}", app.cfg.port);

    let user = app.db_service.find_user(1);
    app.cache.set("user:1", &user).await?;

    let cached: Option<User> = app.cache.get("user:1").await?;
    println!("cache.get = {cached:?}");

    app.shutdown().await;
    Ok(())
}

pub async fn run() {
    crate::title("Bai 12: di::wire - tu dong DI tu file goi-y");
    demo().await.unwrap();
}
