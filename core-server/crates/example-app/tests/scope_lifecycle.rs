//! AC10 through the HTTP pipeline: one scoped instance per request, released after success,
//! error and cancellation when nothing else owns it.

mod common;

use axum::Router;
use axum::http::{Method, StatusCode};
use common::{empty, send};
use framework_core::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use tower::ServiceExt;

/// Counters are per-test (each test gets its own `Counters` via the injector).
#[derive(Default)]
struct Counters {
    created: AtomicUsize,
    dropped: AtomicUsize,
}

struct Tracked {
    counters: Arc<Counters>,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.counters.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

/// Two scoped services that both depend on `Tracked`.
struct UsesA(Arc<Tracked>);
struct UsesB(Arc<Tracked>);

/// Lets the cancellation test wait until the handler has started.
static STARTED: OnceLock<Semaphore> = OnceLock::new();
/// Escaped references (stored beyond the request).
static ESCAPED: Mutex<Vec<Arc<Tracked>>> = Mutex::new(Vec::new());

#[route(path = "/ok", methods = [GET], inject = [UsesA, UsesB])]
async fn ok(a: Arc<UsesA>, b: Arc<UsesB>) -> bool {
    Arc::ptr_eq(&a.0, &b.0) // same scoped instance within the request
}

#[route(path = "/fail", methods = [GET], inject = [Tracked])]
async fn fail(tracked: Arc<Tracked>) -> Result<bool, AppError> {
    let _ = tracked;
    Err(AppError::conflict("always fails"))
}

#[route(path = "/hang", methods = [GET], inject = [Tracked])]
async fn hang(tracked: Arc<Tracked>) -> bool {
    let _ = &tracked;
    STARTED.get_or_init(|| Semaphore::new(0)).add_permits(1);
    std::future::pending::<()>().await;
    true
}

#[route(path = "/escape", methods = [GET], inject = [Tracked])]
async fn escape(tracked: Arc<Tracked>) -> bool {
    ESCAPED.lock().unwrap().push(tracked);
    true
}

fn router(counters: Arc<Counters>) -> Router {
    let mut injector = Injector::new();
    injector.add_scoped::<Tracked>(move || {
        counters.created.fetch_add(1, Ordering::SeqCst);
        Tracked {
            counters: Arc::clone(&counters),
        }
    });
    injector.add_scoped_factory::<UsesA>(|r| Ok(Arc::new(UsesA(r.get()?))));
    injector.add_scoped_factory::<UsesB>(|r| Ok(Arc::new(UsesB(r.get()?))));
    let mut group = Route::new("/");
    group
        .add_handler(ok_route())
        .add_handler(fail_route())
        .add_handler(hang_route())
        .add_handler(escape_route());
    let mut server = Server::new("127.0.0.1", 0);
    server.use_injector(injector).add_route(group);
    server.build_router().unwrap()
}

#[tokio::test]
async fn same_instance_within_request_and_released_after_success() {
    let counters = Arc::new(Counters::default());
    let app = router(Arc::clone(&counters));
    for round in 1..=3 {
        let response = send(&app, empty(Method::GET, "/ok")).await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.json(), true, "UsesA and UsesB share one Tracked");
        assert_eq!(
            counters.created.load(Ordering::SeqCst),
            round,
            "one instance per request"
        );
        assert_eq!(
            counters.dropped.load(Ordering::SeqCst),
            round,
            "released after the request"
        );
    }
}

#[tokio::test]
async fn released_after_error() {
    let counters = Arc::new(Counters::default());
    let app = router(Arc::clone(&counters));
    let response = send(&app, empty(Method::GET, "/fail")).await;
    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(counters.created.load(Ordering::SeqCst), 1);
    assert_eq!(counters.dropped.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn released_after_cancellation() {
    let counters = Arc::new(Counters::default());
    let app = router(Arc::clone(&counters));
    let started = STARTED.get_or_init(|| Semaphore::new(0));

    let request = tokio::spawn(app.oneshot(empty(Method::GET, "/hang")));
    // Wait until the handler holds the scoped instance, then cancel the request.
    tokio::time::timeout(Duration::from_secs(5), started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert_eq!(counters.created.load(Ordering::SeqCst), 1);
    assert_eq!(counters.dropped.load(Ordering::SeqCst), 0);
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(
        counters.dropped.load(Ordering::SeqCst),
        1,
        "released on cancellation"
    );
}

#[tokio::test]
async fn escaped_arc_outlives_the_request() {
    let counters = Arc::new(Counters::default());
    let app = router(Arc::clone(&counters));
    assert_eq!(
        send(&app, empty(Method::GET, "/escape")).await.status,
        StatusCode::OK
    );
    assert_eq!(
        counters.dropped.load(Ordering::SeqCst),
        0,
        "still owned by ESCAPED"
    );
    ESCAPED.lock().unwrap().clear();
    assert_eq!(
        counters.dropped.load(Ordering::SeqCst),
        1,
        "released by its last owner"
    );
}
