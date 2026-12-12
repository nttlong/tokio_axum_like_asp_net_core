use unvs::web::prelude::*;

#[injectable]
pub struct Clock;

pub trait Store: Send + Sync {}

#[injectable]
pub struct MemoryStore;

impl Store for MemoryStore {}

#[injectable]
pub struct AuditService {
    context: Arc<RequestContextAccessor>,
    clock: Arc<Clock>,
    store: Arc<dyn Store>,
    #[no_inject]
    counter: std::sync::atomic::AtomicU32,
}

#[injectable]
pub struct Pair(Arc<Clock>, #[no_inject] u8);

pub struct Connection {
    pub url: String,
}

fn main() {
    let audit = AuditService::new(
        Arc::new(RequestContextAccessor::new()),
        Arc::new(Clock::new()),
        Arc::new(MemoryStore::new()),
    );
    let _ = (&audit.context, &audit.clock, &audit.store, &audit.counter);
    let pair = Pair::new(Arc::new(Clock::new()));
    let _ = (&pair.0, pair.1);
    assert_eq!(AuditService::dependencies().len(), 3);

    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, AuditService, Clock, Pair, MemoryStore);
    bind!(server, dyn Store => MemoryStore);
    server.factory::<Connection, (Arc<Clock>,), std::convert::Infallible>(|(_clock,)| {
        Ok(Connection {
            url: "mem://".to_owned(),
        })
    });
    server.async_factory::<u64, (), std::io::Error, _>(|()| async { Ok(7) });
    server.instance(Arc::new(String::from("shared")));
    server.factory_of::<Connection, (Arc<String>,)>(|(url,)| Connection {
        url: url.to_string(),
    });
}
