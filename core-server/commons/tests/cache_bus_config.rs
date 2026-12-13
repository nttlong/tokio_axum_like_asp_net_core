use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use unvs_commons::{
    BusSettings, Cache, CacheExt, CacheSettings, Config, FjallCache, GraphBuilder, MemcachedCache,
    MemoryBus, MemoryCache, MessageBus, MessageBusExt, injectable,
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Profile {
    name: String,
    age: u8,
}

#[tokio::test]
async fn memory_cache_stores_bytes_strings_and_json() {
    let cache = MemoryCache::new();
    cache.set_bytes("raw", vec![1, 2, 3], None).await.unwrap();
    assert_eq!(cache.get_bytes("raw").await.unwrap(), Some(vec![1, 2, 3]));

    cache.set_string("greeting", "xin chao", None).await.unwrap();
    assert_eq!(
        cache.get_string("greeting").await.unwrap().as_deref(),
        Some("xin chao")
    );

    let profile = Profile {
        name: "an".into(),
        age: 30,
    };
    cache.set("profile", &profile).await.unwrap();
    assert_eq!(cache.get::<Profile>("profile").await.unwrap(), Some(profile));

    assert!(cache.remove("raw").await.unwrap());
    assert!(!cache.remove("raw").await.unwrap());
    assert_eq!(cache.get_bytes("missing").await.unwrap(), None);
    assert_eq!(cache.len(), 2);
}

#[tokio::test]
async fn memory_cache_expires_entries() {
    let cache = MemoryCache::new();
    cache
        .set_bytes("short", b"x".to_vec(), Some(Duration::from_millis(20)))
        .await
        .unwrap();
    cache.set_bytes("long", b"y".to_vec(), None).await.unwrap();
    assert!(cache.get_bytes("short").await.unwrap().is_some());
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(cache.get_bytes("short").await.unwrap(), None);
    assert_eq!(cache.len(), 1);
    cache
        .set_bytes("gone", b"z".to_vec(), Some(Duration::from_millis(1)))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(cache.purge_expired(), 1);
}

#[tokio::test]
async fn memory_bus_delivers_to_every_subscriber_of_a_topic() {
    let bus = MemoryBus::new();
    assert_eq!(bus.deliver("orders", b"nobody listens".to_vec()), 0);

    let mut first = bus.subscribe("orders").await.unwrap();
    let mut second = bus.subscribe("orders").await.unwrap();
    let mut other = bus.subscribe("users").await.unwrap();
    assert_eq!(bus.subscribers("orders"), 2);

    assert_eq!(bus.deliver("orders", b"created".to_vec()), 2);
    bus.publish_json("users", &Profile { name: "binh".into(), age: 5 })
        .await
        .unwrap();

    let a = first.recv().await.unwrap();
    let b = second.recv().await.unwrap();
    assert_eq!(a.text(), Some("created"));
    assert_eq!(b.text(), Some("created"));
    assert_eq!(&*a.topic, "orders");
    assert_eq!(first.topic(), "orders");
    let user: Profile = other.recv().await.unwrap().json().unwrap();
    assert_eq!(user.name, "binh");

    drop(second);
    assert_eq!(bus.subscribers("orders"), 1);
}

#[tokio::test]
async fn slow_subscriber_counts_missed_messages() {
    let bus = MemoryBus::with_capacity(2);
    let mut slow = bus.subscribe_memory("ticks");
    for i in 0..5 {
        bus.publish_str("ticks", &i.to_string()).await.unwrap();
    }
    let first = slow.next().await.unwrap();
    assert_eq!(first.text(), Some("3"));
    assert_eq!(unvs_commons::Subscription::missed(&slow), 3);
}

#[derive(Debug, Deserialize)]
struct ServerSettings {
    bind: String,
    port: u16,
}

#[injectable(crate = unvs_commons)]
struct App {
    settings: Arc<ServerSettings>,
    cache: Arc<dyn Cache>,
    bus: Arc<dyn MessageBus>,
}

#[tokio::test]
async fn graph_wires_config_sections_cache_and_bus() {
    let config = Config::from_yaml("server:\n  bind: 0.0.0.0\n  port: 9000\n").unwrap();
    let mut builder = GraphBuilder::new();
    builder
        .use_config(config)
        .config_section::<ServerSettings>("server")
        .use_memory_cache()
        .use_memory_bus();
    builder.provide::<App>();
    let graph = builder.build().await.unwrap();

    let app = graph.get::<App>().unwrap();
    assert_eq!(app.settings.bind, "0.0.0.0");
    assert_eq!(app.settings.port, 9000);

    app.cache.set_string("k", "v", None).await.unwrap();
    let same = graph.get::<MemoryCache>().unwrap();
    assert_eq!(same.get_string("k").await.unwrap().as_deref(), Some("v"));

    let mut sub = app.bus.subscribe("t").await.unwrap();
    graph
        .get::<dyn MessageBus>()
        .unwrap()
        .publish_str("t", "hi")
        .await
        .unwrap();
    assert_eq!(sub.recv().await.unwrap().text(), Some("hi"));
}

#[tokio::test]
async fn missing_config_section_fails_at_startup() {
    let mut builder = GraphBuilder::new();
    builder
        .use_config(Config::from_yaml("other: 1\n").unwrap())
        .config_section::<ServerSettings>("server");
    let error = builder.build().await.unwrap_err();
    assert!(error.to_string().contains("server"), "{error}");
}

#[derive(Debug, Deserialize, PartialEq)]
struct AppInfo {
    bind: String,
    port: u16,
}

#[test]
fn typed_config_is_the_developer_struct() {
    let config = Config::<AppInfo>::parse("bind: 127.0.0.1\nport: 8080\n").unwrap();
    assert_eq!(config.port, 8080);
    assert_eq!(config.bind, "127.0.0.1");
    assert!(Config::<AppInfo>::parse("bind: x\n").is_err());

    let raw = Config::from_yaml("server:\n  bind: a\n  port: 1\n").unwrap();
    let server = raw.typed::<AppInfo>("server").unwrap();
    assert_eq!(*server.value().as_ref(), AppInfo { bind: "a".into(), port: 1 });
    assert_eq!(server.get::<u16>("server.port").unwrap(), 1);
}

#[tokio::test]
async fn typed_config_registers_the_struct_in_the_graph() {
    #[injectable(crate = unvs_commons)]
    struct Uses {
        info: Arc<AppInfo>,
        config: Arc<Config<AppInfo>>,
    }
    let mut builder = GraphBuilder::new();
    builder.use_config(Config::<AppInfo>::parse("bind: b\nport: 2\n").unwrap());
    builder.provide::<Uses>();
    let graph = builder.build().await.unwrap();
    let uses = graph.get::<Uses>().unwrap();
    assert_eq!(uses.info.port, 2);
    assert!(Arc::ptr_eq(&uses.info, uses.config.value()));
    assert!(!graph.contains::<()>());
}

fn scratch(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "unvs-commons-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[tokio::test]
async fn fjall_cache_persists_across_reopen_and_expires() {
    let dir = scratch("fjall");
    {
        let cache = FjallCache::open(&dir).unwrap();
        cache.set_string("keep", "disk", None).await.unwrap();
        cache
            .set_bytes("short", b"x".to_vec(), Some(Duration::from_millis(20)))
            .await
            .unwrap();
        cache.persist().unwrap();
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    let cache = FjallCache::open(&dir).unwrap();
    assert_eq!(cache.get_string("keep").await.unwrap().as_deref(), Some("disk"));
    assert_eq!(cache.get_bytes("short").await.unwrap(), None);
    assert!(cache.remove("keep").await.unwrap());
    assert!(!cache.remove("keep").await.unwrap());
    drop(cache);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn fake_memcached() -> String {
    use std::collections::HashMap;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut store: HashMap<String, Vec<u8>> = HashMap::new();
        loop {
            let mut line = String::new();
            if socket.read_line(&mut line).await.unwrap() == 0 {
                return;
            }
            let parts: Vec<&str> = line.trim_end().split(' ').collect();
            let reply: Vec<u8> = match parts[0] {
                "set" => {
                    let size: usize = parts[4].parse().unwrap();
                    let mut data = vec![0; size + 2];
                    socket.read_exact(&mut data).await.unwrap();
                    data.truncate(size);
                    store.insert(parts[1].to_string(), data);
                    b"STORED\r\n".to_vec()
                }
                "get" => match store.get(parts[1]) {
                    Some(data) => {
                        let mut out = format!("VALUE {} 0 {}\r\n", parts[1], data.len()).into_bytes();
                        out.extend_from_slice(data);
                        out.extend_from_slice(b"\r\nEND\r\n");
                        out
                    }
                    None => b"END\r\n".to_vec(),
                },
                "delete" => match store.remove(parts[1]) {
                    Some(_) => b"DELETED\r\n".to_vec(),
                    None => b"NOT_FOUND\r\n".to_vec(),
                },
                _ => b"ERROR\r\n".to_vec(),
            };
            socket.get_mut().write_all(&reply).await.unwrap();
        }
    });
    address
}

#[tokio::test]
async fn memcached_cache_speaks_the_text_protocol() {
    let address = fake_memcached().await;
    let cache = MemcachedCache::connect(&format!("memcache://{address}")).await.unwrap();
    assert_eq!(cache.get_bytes("absent").await.unwrap(), None);
    cache.set_bytes("bin", vec![0, 13, 10, 255], Some(Duration::from_secs(5))).await.unwrap();
    assert_eq!(cache.get_bytes("bin").await.unwrap(), Some(vec![0, 13, 10, 255]));
    cache.set("p", &Profile { name: "c".into(), age: 1 }).await.unwrap();
    assert_eq!(cache.get::<Profile>("p").await.unwrap().unwrap().name, "c");
    assert!(cache.remove("bin").await.unwrap());
    assert!(!cache.remove("bin").await.unwrap());
    assert!(cache.get_bytes("has space").await.is_err());
}

#[tokio::test]
async fn settings_pick_the_backend_from_config() {
    let dir = scratch("settings");
    let yaml = format!(
        "cache:\n  provider: fjall\n  path: '{}'\nbus:\n  provider: memory\n  capacity: 8\n",
        dir.display()
    );
    let mut builder = GraphBuilder::new();
    builder
        .use_config(Config::from_yaml(&yaml).unwrap())
        .use_cache_from_config("cache")
        .use_bus_from_config("bus");
    let graph = builder.build().await.unwrap();
    let cache = graph.get::<dyn Cache>().unwrap();
    cache.set_string("k", "fjall", None).await.unwrap();
    assert_eq!(cache.get_string("k").await.unwrap().as_deref(), Some("fjall"));
    let bus = graph.get::<dyn MessageBus>().unwrap();
    let mut sub = bus.subscribe("x").await.unwrap();
    bus.publish_str("x", "ok").await.unwrap();
    assert_eq!(sub.recv().await.unwrap().text(), Some("ok"));
    drop((graph, cache));
    let _ = std::fs::remove_dir_all(&dir);

    let parsed: CacheSettings = Config::from_yaml("provider: redis\nurl: redis://h:6379\n")
        .unwrap()
        .get("")
        .unwrap();
    assert_eq!(parsed, CacheSettings::Redis { url: "redis://h:6379".into() });
    let parsed: BusSettings = Config::from_yaml("provider: kafka\nbrokers: [a:9092, b:9092]\n")
        .unwrap()
        .get("")
        .unwrap();
    assert_eq!(parsed, BusSettings::Kafka { brokers: vec!["a:9092".into(), "b:9092".into()] });
    assert!(Config::from_yaml("provider: mongo\n").unwrap().get::<CacheSettings>("").is_err());
}

#[tokio::test]
async fn unreachable_backend_fails_at_startup() {
    let mut builder = GraphBuilder::new();
    builder.use_redis_cache("redis://127.0.0.1:1");
    assert!(builder.build().await.is_err());
    let mut builder = GraphBuilder::new();
    builder.use_nats_bus("nats://127.0.0.1:1");
    assert!(builder.build().await.is_err());
}
