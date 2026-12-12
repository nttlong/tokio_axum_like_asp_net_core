//! AC13: concurrent requests with distinct inputs do not leak state into each other.

mod common;

use axum::http::{Method, StatusCode};
use common::{build_test_router, empty, json, send};
use framework_core::prelude::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_searches_return_their_own_input() {
    let app = build_test_router();
    let tasks: Vec<_> = (0..500)
        .map(|i| {
            let app = app.clone();
            tokio::spawn(async move {
                let name = format!("user-{i}");
                let response = if i % 2 == 0 {
                    send(
                        &app,
                        empty(Method::GET, &format!("/api/users/search?name={name}")),
                    )
                    .await
                } else {
                    send(
                        &app,
                        json(
                            Method::POST,
                            "/api/users/search",
                            &format!(r#"{{"name":"{name}"}}"#),
                        ),
                    )
                    .await
                };
                assert_eq!(response.status, StatusCode::OK);
                assert_eq!(response.json()["name"], name);
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
}

static NEXT_STATE: AtomicUsize = AtomicUsize::new(1);

/// Request-scoped mutable state: if scopes leaked between requests, values would mix.
struct RequestState {
    instance: usize,
    value: Mutex<Option<String>>,
}

#[derive(serde::Deserialize)]
struct Echo {
    value: String,
    delay_ms: u64,
}

#[derive(serde::Serialize)]
struct Echoed {
    value: String,
    instance: usize,
}

#[route(path = "/echo", methods = [POST], inject = [RequestState])]
async fn echo(input: Echo, state: Arc<RequestState>) -> Echoed {
    *state.value.lock().unwrap() = Some(input.value);
    // Yield with the value stored, so other requests interleave.
    tokio::time::sleep(Duration::from_millis(input.delay_ms)).await;
    let value = state.value.lock().unwrap().clone().unwrap_or_default();
    Echoed {
        value,
        instance: state.instance,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scoped_state_is_isolated_per_request() {
    let mut injector = Injector::new();
    injector.add_scoped::<RequestState>(|| RequestState {
        instance: NEXT_STATE.fetch_add(1, Ordering::SeqCst),
        value: Mutex::new(None),
    });
    let mut group = Route::new("/");
    group.add_handler(echo_route());
    let mut server = Server::new("127.0.0.1", 0);
    server.use_injector(injector).add_route(group);
    let app = server.build_router().unwrap();

    let tasks: Vec<_> = (0..200u64)
        .map(|i| {
            let app = app.clone();
            tokio::spawn(async move {
                let body = format!(r#"{{"value":"v{i}","delay_ms":{}}}"#, (i * 7) % 15);
                let response = send(&app, json(Method::POST, "/echo", &body)).await;
                assert_eq!(response.status, StatusCode::OK);
                let echoed = response.json();
                assert_eq!(echoed["value"], format!("v{i}"));
                echoed["instance"].as_u64().unwrap()
            })
        })
        .collect();
    let mut instances = Vec::new();
    for task in tasks {
        instances.push(task.await.unwrap());
    }
    instances.sort_unstable();
    instances.dedup();
    assert_eq!(
        instances.len(),
        200,
        "every request got its own scoped instance"
    );
}
