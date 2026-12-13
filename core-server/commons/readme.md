# unvs_commons

Building blocks shared by every unvs application, console or web. `unvs_web` uses it, but nothing here depends on HTTP.

| Module | What it gives you | Feature |
|---|---|---|
| `di` | `GraphBuilder`, `Graph`, `#[injectable]`, `provide!`, `bind!`, lifecycle hooks, `Container` scopes | always |
| `config` | `Config<T>` typed to your own struct, `ConfigLoader` (YAML files, env vars, overrides), `Secret` | `config` |
| `cache` | `Cache` trait; `MemoryCache`, `FjallCache` (embedded disk store), `MemcachedCache`, `RedisCache` | `cache-*` |
| `bus` | `MessageBus` trait; `MemoryBus`, `RedisBus` (Pub/Sub), `RedisStreamBus`, `NatsBus`, `KafkaBus`, `RabbitMqBus` | `bus-*` |

Every backend is on by default. An app that wants a small build turns them off with `default-features = false` and picks what it needs.

## Typed config

Declare your own struct; no trait is needed.

```text
#[derive(Deserialize)]
struct AppInfo { bind: String, port: u16 }

let config = Config::<AppInfo>::new("config.yaml")?;
println!("{}:{}", config.bind, config.port);

let server = Config::<ServerInfo>::section("config.yaml", "server")?;
```

`Config<T>` derefs to `T`. `builder.use_config(config)` registers both `Arc<Config<T>>` and `Arc<T>`, so services can take `Arc<AppInfo>` directly. Untyped `Config` (`Config<()>`) still reads any path with `get::<T>("a.b")`.

## Automatic wiring

`provide::<T>()` also registers everything `T` needs, recursively, so one call wires a whole tree.

| Field or constructor parameter | Registered automatically as |
|---|---|
| `Arc<S>` where `S` is `#[injectable]` | `S`, and then its own dependencies |
| `Arc<Config<X>>` | `X` read from the root of the loaded config |
| `#[config] Arc<X>` / `#[config("db")] Arc<X>` | `X` read from the whole file / from section `db` |
| `Arc<dyn Cache>` | `MemoryCache` |
| `Arc<dyn MessageBus>` | `MemoryBus` |

Anything you register yourself (`provide!`, `factory`, `bind!`, `use_redis_cache`, ...) wins over the automatic choice, whatever the order. Other trait objects still need `bind!`: Rust cannot discover implementations on its own.

`#[injectable]` also goes on an `impl` block, for constructor injection. It uses the `#[inject]` function, or `new`; returning `Result<Self, E>` is allowed.

```text
struct DbService { url: String }

#[injectable]
impl DbService {
    fn new(cfg: Arc<Config<AppInfo>>) -> Self {
        Self { url: format!("{}:{}", cfg.bind, cfg.port) }
    }
}

#[injectable]
struct AppContainer {
    cfg: Arc<Config<AppInfo>>,
    db_service: Arc<DbService>,
    cache: Arc<dyn Cache>,
}

let app = di::wire::<AppContainer>().await?;
app.cache.set("user:1", &user).await?;
let user: Option<User> = app.cache.get("user:1").await?;
app.shutdown().await;
```

`di::wire::<T>()` loads `config.yaml` from the executable's folder, else from the current folder, else starts empty. It takes the cache from a `cache:` section and the bus from a `bus:` section when present, builds the graph and returns `Wired<T>`, which derefs to `T`. Use `di::wire_with::<T>(|builder| ...)` to add or override registrations. `Config::<T>::from_exe_dir()` reads the `config.yaml` beside the executable.

## Cache API

`get::<T>(key)`, `set(key, &value)` and `set_with_ttl(key, &value, ttl)` store values as JSON. `get_string`/`set_string` store text, and the trait methods `get_bytes`/`set_bytes`/`remove` work on raw bytes.

## Backends

| Backend | Builder call | Settings (`provider:`) | Notes |
|---|---|---|---|
| `MemoryCache` | `use_memory_cache()` | `memory` | per process, TTL |
| `FjallCache` | `use_fjall_cache(path)` | `fjall` + `path` | embedded LSM store on disk (the Rust counterpart of Badger); survives restarts |
| `MemcachedCache` | `use_memcached_cache("memcache://host:11211")` | `memcached` + `url` | built-in text-protocol client, reconnects after errors |
| `RedisCache` | `use_redis_cache("redis://host:6379")` | `redis` + `url` | `ConnectionManager`, reconnects automatically |
| `MemoryBus` | `use_memory_bus()` | `memory` (+ `capacity`) | in process |
| `RedisBus` | `use_redis_bus(url)` | `redis` + `url` | Pub/Sub: only live subscribers receive |
| `RedisStreamBus` | `use_redis_stream_bus(url, max_len)` | `redis_streams` + `url` (+ `max_len`) | stored in a stream; subscribers start at new entries |
| `NatsBus` | `use_nats_bus("nats://host:4222")` | `nats` + `url` | core NATS subjects |
| `KafkaBus` | `use_kafka_bus(vec!["host:9092".into()])` | `kafka` + `brokers` | partition 0, topic created if missing, gzip/snappy |
| `RabbitMqBus` | `use_rabbitmq_bus("amqp://host:5672/%2f")` | `rabbitmq` + `url` | fanout exchange per topic, one temporary queue per subscriber |

Each builder call connects while the graph builds, so an unreachable server fails `build()` at startup. The concrete type and the trait (`dyn Cache` or `dyn MessageBus`) resolve to the same instance. For any other backend, implement the trait and register it with `use_cache_backend` / `use_bus_backend`, `bind!` or `instance`.

### Choosing the backend from config

```yaml
cache:
  provider: redis
  url: redis://127.0.0.1:6379
bus:
  provider: kafka
  brokers: [127.0.0.1:9092]
```

```text
builder
    .use_config(Config::load("config.yaml")?)
    .use_cache_from_config("cache")
    .use_bus_from_config("bus");
```

## Console app

```toml
[dependencies]
unvs_commons = { path = "../commons" }
tokio = { version = "1", features = ["full"] }
serde = { version = "1", features = ["derive"] }
```

```rust
use serde::Deserialize;
use std::sync::Arc;
use unvs_commons::{Cache, CacheExt, Config, GraphBuilder, MessageBus, MessageBusExt, injectable, provide};

#[derive(Deserialize)]
struct ServerSettings {
    bind: String,
    port: u16,
}

#[injectable(crate = unvs_commons)]
struct Worker {
    settings: Arc<ServerSettings>,
    cache: Arc<dyn Cache>,
    bus: Arc<dyn MessageBus>,
}

#[tokio::main]
async fn main() -> Result<(), unvs_commons::BoxError> {
    let mut builder = GraphBuilder::new();
    builder
        .use_config(Config::load("config.yaml")?)
        .config_section::<ServerSettings>("server")
        .use_memory_cache()
        .use_memory_bus();
    provide!(builder, Worker);
    let graph = builder.build().await?;

    let worker = graph.get::<Worker>()?;
    let mut events = worker.bus.subscribe("events").await?;
    worker.cache.set_string("last", "started", None).await?;
    worker.bus.publish_str("events", "started").await?;
    let message = events.recv().await;
    println!("{}:{} got {:?}", worker.settings.bind, worker.settings.port, message.as_ref().and_then(|m| m.text()));
    Ok(())
}
```

## GraphBuilder helpers

| Call | Registers |
|---|---|
| `use_config(config)` | `Arc<Config<T>>`, and `Arc<T>` when typed |
| `config_section::<T>("a.b")` | `Arc<T>` deserialized from that path when the graph builds; a missing or invalid section fails `build()`. `""` means the whole file |
| `use_memory_cache()`, `use_fjall_cache`, `use_memcached_cache`, `use_redis_cache` | the backend and `dyn Cache` (same instance) |
| `use_memory_bus()`, `use_redis_bus`, `use_redis_stream_bus`, `use_nats_bus`, `use_kafka_bus`, `use_rabbitmq_bus` | the backend and `dyn MessageBus` (same instance) |
| `use_cache(settings)` / `use_cache_from_config(path)` | `dyn Cache` picked by `provider` |
| `use_bus(settings)` / `use_bus_from_config(path)` | `dyn MessageBus` picked by `provider` |

In a web app the server already registers `Arc<Config>`, so only `config_section` is needed there.

## Message bus semantics

- `subscribe(topic).await` returns a `Subscription`; `recv().await` yields the next `Message` (`topic`, `payload`, `text()`, `json::<T>()`).
- Subscribe before publishing: every backend delivers only messages published after the subscription starts.
- `MemoryBus` keeps the last `capacity` messages (default 1024) per topic for slow subscribers; one that falls further behind skips ahead and `missed()` counts the skipped messages. `MemoryBus::deliver` returns how many subscribers got a message.
- Dropping a `Subscription` unsubscribes it.

## Features

| Feature | Enables |
|---|---|
| `config` | typed `Config<T>`, `use_config`, `config_section`, `use_*_from_config` (implies `serde`) |
| `serde` | `CacheSettings`, `BusSettings`, typed `get`/`set`/`set_with_ttl`, `publish_json`, `Message::json` |
| `cache-all` | `cache-redis`, `cache-memcached`, `cache-fjall` |
| `bus-all` | `bus-redis`, `bus-nats`, `bus-kafka`, `bus-rabbitmq` |

Default: `config`, `cache-all`, `bus-all`. With `default-features = false` you get DI, `MemoryCache` and `MemoryBus` only.
