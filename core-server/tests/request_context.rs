use axum::body::{Body, Bytes, to_bytes};
use http::{Method, Request, StatusCode, header};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tower::ServiceExt;
use unvs::web::context::WeakRequestContext;
use unvs::web::prelude::*;
use unvs::web::{ContextError, Routes};

static DROPS: AtomicUsize = AtomicUsize::new(0);

struct DropProbe;

impl Drop for DropProbe {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct WeakSlot(Mutex<Option<WeakRequestContext>>);

impl WeakSlot {
    fn set(&self, context: &RequestContext) {
        *self.0.lock().unwrap() = Some(context.downgrade());
    }

    fn alive(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(WeakRequestContext::is_alive)
    }
}

#[injectable]
pub struct Auditor {
    context: Arc<RequestContextAccessor>,
}

impl Auditor {
    pub fn current(&self) -> Result<RequestContext, ContextError> {
        self.context.current()
    }
}

#[derive(serde::Deserialize)]
pub struct Note {
    pub text: String,
}

#[derive(serde::Serialize)]
pub struct Echo {
    pub text: String,
    pub raw: String,
    pub same_bytes: bool,
}

#[controller("/ctx")]
pub struct ContextController {
    auditor: Arc<Auditor>,
    context: Arc<RequestContextAccessor>,
    slot: Arc<WeakSlot>,
}

#[routes]
impl ContextController {
    #[route(path = "/info/{tenant}/{id}", methods = [GET])]
    async fn info(&self, tenant: String, id: u32) -> Result<serde_json::Value, AppError> {
        let ctx = self.context.current()?;
        let audited = self.auditor.current()?;
        Ok(serde_json::json!({
            "tenant": tenant,
            "id": id,
            "relative_url": ctx.relative_url(),
            "path": ctx.path(),
            "query": ctx.query_string(),
            "q": ctx.query_param("q"),
            "matched_route": ctx.matched_route(),
            "route_id": ctx.route_param("id"),
            "cookie": ctx.cookie("session"),
            "same_context": ctx.same_request(&audited),
            "authenticated": ctx.is_authenticated(),
        }))
    }

    #[route(path = "/echo", methods = [POST])]
    async fn echo(&self, note: Note) -> Result<Echo, AppError> {
        let ctx = self.context.current()?;
        let first = ctx.buffered_body().cloned().unwrap_or_default();
        let second = ctx.buffered_body().cloned().unwrap_or_default();
        Ok(Echo {
            text: note.text,
            raw: String::from_utf8_lossy(&first).into_owned(),
            same_bytes: first == second && first.as_ptr() == second.as_ptr(),
        })
    }

    #[route(path = "/stream", methods = [PUT], body = stream)]
    async fn stream(&self) -> Result<serde_json::Value, AppError> {
        let ctx = self.context.current()?;
        let buffered = ctx.buffered_body().is_some();
        let mut stream = ctx.take_body_stream()?;
        let second_take = ctx.take_body_stream().is_err();
        let mut chunks = 0;
        let mut bytes = 0;
        while let Some(chunk) = stream.next_chunk().await? {
            chunks += 1;
            bytes += chunk.len();
            assert!(self.context.current().is_ok());
        }
        Ok(serde_json::json!({
            "buffered": buffered,
            "second_take_fails": second_take,
            "chunks": chunks,
            "bytes": bytes,
        }))
    }

    #[route(path = "/children", methods = [GET])]
    async fn children(&self) -> Result<serde_json::Value, AppError> {
        let ctx = self.context.current()?;
        let accessor = Arc::clone(&self.context);
        let propagated = self
            .context
            .propagate(async move { accessor.current().map(|c| c.request_id().to_owned()) })?
            .await?;
        let accessor = Arc::clone(&self.context);
        let spawned = self
            .context
            .spawn(async move { accessor.current().map(|c| c.request_id().to_owned()) })?
            .await
            .map_err(AppError::internal)??;
        let accessor = Arc::clone(&self.context);
        let detached = tokio::spawn(async move { accessor.current().is_err() })
            .await
            .map_err(AppError::internal)?;
        Ok(serde_json::json!({
            "id": ctx.request_id(),
            "propagated": propagated,
            "spawned": spawned,
            "detached_has_no_context": detached,
        }))
    }

    #[route(path = "/probe", methods = [GET])]
    async fn probe(&self, input: ProbeInput) -> Result<String, AppError> {
        let ctx = self.context.current()?;
        ctx.set_attribute("probe", DropProbe);
        self.slot.set(&ctx);
        match input.mode.as_str() {
            "fail" => Err(AppError::bad_request("requested failure")),
            "slow" => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok("late".to_owned())
            }
            _ => Ok("ok".to_owned()),
        }
    }
}

#[derive(serde::Deserialize)]
pub struct ProbeInput {
    pub mode: String,
}

async fn app_with(slot: Arc<WeakSlot>, body_limit: Option<usize>) -> axum::Router {
    let mut server = Server::new("127.0.0.1", 0);
    server.instance(slot);
    unvs::web::provide!(server, Auditor);
    server.add_controller::<ContextController>();
    if let Some(limit) = body_limit {
        server.body_limit(limit);
    }
    server.build_router().await.unwrap()
}

async fn app() -> axum::Router {
    app_with(Arc::new(WeakSlot::default()), None).await
}

async fn call(app: &axum::Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let Ok(response) = app.clone().oneshot(request).await;
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

fn get(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn accessor_is_injected_and_one_request_shares_one_context() {
    let (status, body) = call(&app().await, get("/ctx/info/acme/7?q=x%20y")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["same_context"], true);
    assert_eq!(body["tenant"], "acme");
    assert_eq!(body["route_id"], "7");
    assert_eq!(body["matched_route"], "/ctx/info/{tenant}/{id}");
    assert_eq!(body["q"], "x y");
    assert_eq!(body["authenticated"], false);
}

#[tokio::test]
async fn original_relative_url_survives_nested_routers() {
    let nested = axum::Router::new().nest("/outer", app().await);
    let request = Request::get("/outer/ctx/info/t/1?q=1&r=%2F")
        .header(header::COOKIE, "session=abc; other=1")
        .body(Body::empty())
        .unwrap();
    let (status, body) = call(&nested, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["relative_url"], "/outer/ctx/info/t/1?q=1&r=%2F");
    assert_eq!(body["path"], "/outer/ctx/info/t/1");
    assert_eq!(body["query"], "q=1&r=%2F");
    assert_eq!(body["cookie"], "abc");
}

#[tokio::test]
async fn buffered_body_is_byte_identical_and_repeatable() {
    let raw = "{ \"text\" :\t\"h\u{e9}llo\" }\n";
    let request = Request::post("/ctx/echo")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(raw))
        .unwrap();
    let (status, body) = call(&app().await, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["text"], "h\u{e9}llo");
    assert_eq!(body["raw"], raw);
    assert_eq!(body["same_bytes"], true);
}

#[tokio::test]
async fn oversized_buffered_and_streamed_bodies_are_413() {
    let app = app_with(Arc::new(WeakSlot::default()), Some(16)).await;
    let big = format!("{{\"text\":\"{}\"}}", "x".repeat(64));
    let request = Request::post("/ctx/echo")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(big))
        .unwrap();
    let (status, body) = call(&app, request).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["title"], "Content Too Large");

    let chunks: Vec<Result<Bytes, std::io::Error>> = (0..8)
        .map(|_| Ok(Bytes::from_static(b"0123456789")))
        .collect();
    let request = Request::put("/ctx/stream")
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .unwrap();
    let (status, body) = call(&app, request).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["status"], 413);
}

#[tokio::test]
async fn streaming_bodies_are_not_buffered_and_have_a_single_consumer() {
    let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::from_static(b"abc")),
        Ok(Bytes::from_static(b"defg")),
        Ok(Bytes::from_static(b"h")),
    ];
    let request = Request::put("/ctx/stream")
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .unwrap();
    let (status, body) = call(&app().await, request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["buffered"], false);
    assert_eq!(body["second_take_fails"], true);
    assert_eq!(body["bytes"], 8);
    assert!(body["chunks"].as_u64().unwrap() >= 2);
}

#[tokio::test]
async fn child_tasks_need_explicit_propagation() {
    let (status, body) = call(&app().await, get("/ctx/children")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["propagated"], body["id"]);
    assert_eq!(body["spawned"], body["id"]);
    assert_eq!(body["detached_has_no_context"], true);
}

#[tokio::test]
async fn context_access_outside_a_request_is_a_typed_error() {
    let accessor = RequestContextAccessor::new();
    assert_eq!(accessor.current().err(), Some(ContextError::Unavailable));
    assert!(!accessor.is_available());
    assert!(accessor.propagate(async {}).is_err());
    assert!(accessor.spawn(async {}).is_err());
    let blocking = std::thread::spawn(|| RequestContextAccessor::new().current().is_err())
        .join()
        .unwrap();
    assert!(blocking);
}

async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    condition()
}

#[tokio::test]
async fn context_is_released_on_success_failure_and_cancellation() {
    let slot = Arc::new(WeakSlot::default());
    let app = app_with(Arc::clone(&slot), None).await;

    let before = DROPS.load(Ordering::SeqCst);
    let (status, _) = call(&app, get("/ctx/probe?mode=ok")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(wait_until(|| !slot.alive()).await, "released after success");
    assert!(wait_until(|| DROPS.load(Ordering::SeqCst) == before + 1).await);

    let (status, body) = call(&app, get("/ctx/probe?mode=fail")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "requested failure");
    assert!(wait_until(|| !slot.alive()).await, "released after failure");
    assert!(wait_until(|| DROPS.load(Ordering::SeqCst) == before + 2).await);

    let pending = app.clone().oneshot(get("/ctx/probe?mode=slow"));
    let timed_out = tokio::time::timeout(Duration::from_millis(100), pending).await;
    assert!(timed_out.is_err(), "the slow request is still running");
    assert!(
        wait_until(|| !slot.alive()).await,
        "released after cancellation"
    );
    assert!(wait_until(|| DROPS.load(Ordering::SeqCst) == before + 3).await);
}

#[tokio::test]
async fn cancellation_is_observable_by_propagated_work() {
    let context = RequestContext::builder().uri("/jobs/1").build().unwrap();
    let accessor = Arc::new(RequestContextAccessor::new());
    let observed = {
        let accessor = Arc::clone(&accessor);
        RequestContextAccessor::scope(context.clone(), async move {
            let watcher = accessor
                .spawn(async {
                    let ctx = RequestContextAccessor::new().current().unwrap();
                    ctx.cancelled().await;
                    ctx.is_cancelled()
                })
                .unwrap();
            accessor.current().unwrap().cancel();
            watcher.await.unwrap()
        })
        .await
    };
    assert!(observed);
    assert!(context.is_cancelled());
}

#[tokio::test]
async fn test_context_builder_and_scope_drive_services_directly() {
    let accessor = Arc::new(RequestContextAccessor::new());
    let auditor = Auditor::new(Arc::clone(&accessor));
    assert!(auditor.current().is_err());
    let context = RequestContext::builder()
        .method(Method::DELETE)
        .uri("/items/9?force=true")
        .header("x-tenant", "acme")
        .route("/items/{id}")
        .route_param("id", "9")
        .user(Identity::new("ann").with_claim("role", "admin"))
        .request_id("fixed-id")
        .build()
        .unwrap();
    let seen =
        RequestContextAccessor::scope(context.clone(), async { auditor.current().unwrap() }).await;
    assert!(seen.same_request(&context));
    assert_eq!(seen.request_id(), "fixed-id");
    assert_eq!(seen.relative_url(), "/items/9?force=true");
    assert_eq!(seen.header("x-tenant"), Some("acme"));
    assert_eq!(seen.route_param("id"), Some("9"));
    assert!(seen.user().unwrap().has_claim("role", "admin"));
    assert!(auditor.current().is_err());
}

#[tokio::test]
async fn generated_routes_hold_one_controller_instance() {
    let slot = Arc::new(WeakSlot::default());
    let controller = Arc::new(ContextController::new(
        Arc::new(Auditor::new(Arc::new(RequestContextAccessor::new()))),
        Arc::new(RequestContextAccessor::new()),
        Arc::clone(&slot),
    ));
    let handlers = Routes::<()>::routes(Arc::clone(&controller));
    assert_eq!(handlers.len(), 5);
    assert_eq!(Arc::strong_count(&controller), 6);
    drop(handlers);
    assert_eq!(Arc::strong_count(&controller), 1);
}
