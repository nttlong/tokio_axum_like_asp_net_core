use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use unvs_commons::{Cache, CacheExt, Config, GraphBuilder, MessageBus, MessageBusExt, injectable};

#[derive(Deserialize)]
struct AppSettings {
    port: u16,
}

#[derive(Deserialize)]
struct DbSettings {
    url: String,
}

#[injectable(crate = unvs_commons)]
struct Clock {}

#[injectable(crate = unvs_commons)]
struct Repo {
    #[config("db")]
    db: Arc<DbSettings>,
    clock: Arc<Clock>,
}

struct Mailer {
    port: u16,
}

#[injectable(crate = unvs_commons)]
impl Mailer {
    fn new(cfg: Arc<Config<AppSettings>>, _clock: Arc<Clock>) -> Self {
        Self { port: cfg.port }
    }
}

struct Checked {
    url: String,
}

#[injectable(crate = unvs_commons)]
impl Checked {
    #[inject]
    fn connect(#[config("db")] db: Arc<DbSettings>) -> Result<Self, std::io::Error> {
        Ok(Self { url: db.url.clone() })
    }
}

#[injectable(crate = unvs_commons)]
struct App {
    repo: Arc<Repo>,
    mailer: Arc<Mailer>,
    checked: Arc<Checked>,
    cache: Arc<dyn Cache>,
    bus: Arc<dyn MessageBus>,
}

fn config() -> Config {
    Config::from_yaml("port: 8080\ndb:\n  url: postgres://h/db\n").unwrap()
}

#[tokio::test]
async fn one_provide_registers_the_whole_tree() {
    let mut builder = GraphBuilder::new();
    builder.use_config(config());
    builder.provide::<App>();
    let graph = builder.build().await.unwrap();
    let app = graph.get::<App>().unwrap();

    assert_eq!(app.repo.db.url, "postgres://h/db");
    assert_eq!(app.mailer.port, 8080);
    assert_eq!(app.checked.url, "postgres://h/db");
    assert!(Arc::ptr_eq(&app.repo.clock, &graph.get::<Clock>().unwrap()));

    app.cache.set("n", &42u32).await.unwrap();
    assert_eq!(app.cache.get::<u32>("n").await.unwrap(), Some(42));

    let mut sub = app.bus.subscribe("t").await.unwrap();
    app.bus.publish_str("t", "hi").await.unwrap();
    assert_eq!(sub.recv().await.unwrap().text(), Some("hi"));
}

static CUSTOM_CLOCKS: AtomicUsize = AtomicUsize::new(0);

#[tokio::test]
async fn explicit_registration_wins_over_auto_registration() {
    let mut builder = GraphBuilder::new();
    builder.use_config(config());
    builder.provide::<App>();
    builder.factory::<Clock, (), std::convert::Infallible>(|()| {
        CUSTOM_CLOCKS.fetch_add(1, Ordering::SeqCst);
        Ok(Clock {})
    });
    builder.provide::<Repo>();
    let graph = builder.build().await.unwrap();
    graph.get::<App>().unwrap();
    assert_eq!(CUSTOM_CLOCKS.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn missing_config_section_still_fails_at_build() {
    let mut builder = GraphBuilder::new();
    builder.use_config(Config::from_yaml("port: 1\n").unwrap());
    builder.provide::<Repo>();
    assert!(builder.build().await.is_err());
}

#[injectable(crate = unvs_commons)]
struct Ping {
    _pong: Arc<Pong>,
}

#[injectable(crate = unvs_commons)]
struct Pong {
    _ping: Arc<Ping>,
}

#[tokio::test]
async fn cycles_are_reported_instead_of_recursing_forever() {
    let mut builder = GraphBuilder::new();
    builder.provide::<Ping>();
    assert!(builder.build().await.is_err());
}

#[injectable(crate = unvs_commons)]
struct Console {
    cache: Arc<dyn Cache>,
    clock: Arc<Clock>,
}

#[tokio::test]
async fn wire_builds_a_container_without_any_registration() {
    let app = unvs_commons::di::wire::<Console>().await.unwrap();
    app.cache.set("k", &"v").await.unwrap();
    assert_eq!(app.cache.get::<String>("k").await.unwrap().as_deref(), Some("v"));
    let _ = &app.clock;
    assert!(app.shutdown().await.is_empty());
}
