mod common;

use axum::http::{Method, StatusCode};
use common::{TempDir, build_app, json, send, test_server};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use unvs::web::RequestContextAccessor;
use unvs::web::prelude::*;

static PROBE_CONSTRUCTIONS: AtomicUsize = AtomicUsize::new(0);

pub struct Probe;

#[derive(Deserialize)]
struct EchoInput {
    n: u64,
}

#[derive(Serialize)]
struct EchoOutput {
    n: u64,
    request_id: String,
    url: String,
    same_context: bool,
}

#[controller("/probe")]
struct ProbeController {
    probe: Arc<Probe>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl ProbeController {
    #[route(path = "/echo", methods = [POST])]
    async fn echo(&self, input: EchoInput) -> Result<EchoOutput, AppError> {
        let _ = &self.probe;
        let before = self.context.current()?;
        tokio::time::sleep(Duration::from_micros(input.n % 7 * 150)).await;
        tokio::task::yield_now().await;
        let after = self.context.current()?;
        let body: serde_json::Value =
            serde_json::from_slice(after.buffered_body().map_or(&[][..], |b| &b[..]))
                .map_err(AppError::internal)?;
        if body["n"] != input.n {
            return Err(AppError::internal(std::io::Error::other("body leaked")));
        }
        Ok(EchoOutput {
            n: input.n,
            request_id: after.request_id().to_owned(),
            url: after.relative_url().to_owned(),
            same_context: before.same_request(&after),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn thousand_concurrent_requests_construct_nothing_and_never_leak_context() {
    let dir = TempDir::new("concurrency");
    let mut server = test_server(&dir);
    server
        .factory::<Probe, (), std::convert::Infallible>(|()| {
            PROBE_CONSTRUCTIONS.fetch_add(1, Ordering::SeqCst);
            Ok(Probe)
        })
        .add_controller::<ProbeController>();
    let app = build_app(server, dir).await;

    let graph = app.app.graph();
    let before = graph.stats();
    let config_reads = app.app.config().reads();
    let controller_builds = || {
        graph
            .construction_order()
            .iter()
            .filter(|name| name.ends_with("ProbeController"))
            .count()
    };
    assert_eq!(controller_builds(), 1);
    assert_eq!(PROBE_CONSTRUCTIONS.load(Ordering::SeqCst), 1);

    let mut tasks = Vec::new();
    for n in 0..1000u64 {
        let router = app.router.clone();
        tasks.push(tokio::spawn(async move {
            let uri = format!("/probe/echo?case={n}");
            let response = send(
                &router,
                json(Method::POST, &uri, &format!(r#"{{"n":{n}}}"#)),
            )
            .await;
            (n, uri, response)
        }));
    }
    let mut ids = HashSet::new();
    for task in tasks {
        let (n, uri, response) = task.await.unwrap();
        assert_eq!(response.status, StatusCode::OK, "{}", response.text());
        let body = response.json();
        assert_eq!(body["n"], n);
        assert_eq!(body["url"], uri);
        assert_eq!(body["same_context"], true);
        let id = body["request_id"].as_str().unwrap().to_owned();
        assert_eq!(response.headers["x-request-id"].to_str().unwrap(), id);
        assert!(ids.insert(id), "request ids are unique");
    }
    assert_eq!(ids.len(), 1000);

    let after = graph.stats();
    assert_eq!(after.constructions, before.constructions);
    assert_eq!(after.resolutions, before.resolutions);
    assert_eq!(app.app.config().reads(), config_reads);
    assert_eq!(PROBE_CONSTRUCTIONS.load(Ordering::SeqCst), 1);
    assert_eq!(controller_builds(), 1);
}
