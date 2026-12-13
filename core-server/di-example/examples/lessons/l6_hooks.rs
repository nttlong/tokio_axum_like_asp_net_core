use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use unvs_commons::{BoxError, GraphBuilder, injectable, provide};

#[injectable(crate = unvs_commons)]
pub struct Cache {
    #[no_inject]
    warm: AtomicBool,
}

#[injectable(crate = unvs_commons)]
pub struct Worker {
    cache: Arc<Cache>,
    #[no_inject]
    running: AtomicBool,
}

pub async fn run() {
    super::title("6. on_start / on_stop hooks");

    let mut builder = GraphBuilder::new();
    provide!(builder, Worker, Cache);
    builder.hook_timeout(Duration::from_secs(5));

    builder.on_start::<Cache, BoxError, _>(|cache| async move {
        cache.warm.store(true, Ordering::SeqCst);
        println!("start Cache");
        Ok(())
    });
    builder.on_start::<Worker, BoxError, _>(|worker| async move {
        println!("start Worker (cache warm = {})", worker.cache.warm.load(Ordering::SeqCst));
        worker.running.store(true, Ordering::SeqCst);
        Ok(())
    });
    builder.on_stop::<Worker, BoxError, _>(|worker| async move {
        worker.running.store(false, Ordering::SeqCst);
        println!("stop Worker");
        Ok(())
    });
    builder.on_stop::<Cache, BoxError, _>(|_| async move {
        println!("stop Cache");
        Ok(())
    });

    let graph = builder.build().await.unwrap();
    println!(
        "worker running: {}",
        graph.get::<Worker>().unwrap().running.load(Ordering::SeqCst)
    );
    let errors = graph.shutdown().await;
    println!("shutdown errors: {}", errors.len());
}
