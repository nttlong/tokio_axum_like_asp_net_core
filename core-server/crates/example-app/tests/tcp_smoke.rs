//! AC15: real-server smoke test over loopback TCP (port 0), including graceful shutdown with an
//! in-flight request. Separate from the in-memory tests, which never open sockets.

use framework_core::prelude::*;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

struct RawResponse {
    status: u16,
    headers: String,
    body: String,
}

/// Minimal HTTP/1.1 client: one request per connection (`Connection: close`).
async fn http(addr: SocketAddr, method: &str, path: &str, json_body: Option<&str>) -> RawResponse {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let body = json_body.unwrap_or("");
    let content_headers = match json_body {
        Some(_) => format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ),
        None => String::new(),
    };
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{content_headers}\r\n{body}"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").expect("complete response");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    RawResponse {
        status,
        headers: head.to_ascii_lowercase(),
        body: body.to_owned(),
    }
}

#[route(path = "/slow", methods = [GET])]
async fn slow() -> &'static str {
    tokio::time::sleep(Duration::from_millis(400)).await;
    "done"
}

#[tokio::test]
async fn serves_get_and_post_over_tcp_and_shuts_down_gracefully() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();

    let mut server = example_app::build_server("127.0.0.1", 0, example_app::production_injector());
    let mut test_routes = Route::new("/test");
    test_routes.add_handler(slow_route());
    server.add_route(test_routes).shutdown_signal(async {
        let _ = stop_rx.await;
    });
    let running = tokio::spawn(server.serve(listener));

    let get = http(addr, "GET", "/api/users/search?name=Long", None).await;
    assert_eq!(get.status, 200);
    assert!(get.headers.contains("content-type: application/json"));
    assert_eq!(get.body, r#"{"id":100,"name":"Long"}"#);

    let post = http(
        addr,
        "POST",
        "/api/users/search",
        Some(r#"{"name":"Long"}"#),
    )
    .await;
    assert_eq!(post.status, 200);
    assert_eq!(post.body, r#"{"id":100,"name":"Long"}"#);

    let missing = http(addr, "GET", "/nope", None).await;
    assert_eq!(missing.status, 404);
    assert!(
        missing
            .headers
            .contains("content-type: application/problem+json")
    );

    // Graceful shutdown: an in-flight request completes after the signal.
    let in_flight = tokio::spawn(http(addr, "GET", "/test/slow", None));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let signalled = Instant::now();
    stop_tx.send(()).unwrap();

    let slow = tokio::time::timeout(Duration::from_secs(5), in_flight)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(slow.status, 200);
    assert_eq!(slow.body, r#""done""#);
    let result = tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .expect("server stops")
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(signalled.elapsed() < Duration::from_secs(5));

    // After shutdown nothing listens any more.
    assert!(TcpStream::connect(addr).await.is_err());
}
