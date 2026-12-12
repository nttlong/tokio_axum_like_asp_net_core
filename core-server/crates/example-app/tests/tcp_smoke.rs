mod common;

use common::{TempDir, test_server};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use unvs::web::ServerError;
use unvs::web::prelude::*;

struct RawResponse {
    status: u16,
    headers: String,
    body: String,
}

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

#[controller("/test")]
struct SlowController;

#[routes]
impl SlowController {
    #[route(path = "/slow", methods = [GET])]
    async fn slow(&self) -> String {
        tokio::time::sleep(Duration::from_millis(400)).await;
        "done".to_owned()
    }
}

#[tokio::test]
async fn serves_get_and_post_over_tcp_and_shuts_down_gracefully() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();

    let dir = TempDir::new("tcp");
    let stopped = Arc::new(Mutex::new(Vec::<&str>::new()));
    let mut server = test_server(&dir);
    let log = Arc::clone(&stopped);
    server.on_stop::<example_app::services::UserStore, std::convert::Infallible, _>(move |_| {
        let log = Arc::clone(&log);
        async move {
            log.lock().unwrap().push("user-store");
            Ok(())
        }
    });
    server
        .add_controller::<SlowController>()
        .shutdown_signal(async {
            let _ = stop_rx.await;
        });
    let running = tokio::spawn(server.serve(listener));

    let get = http(addr, "GET", "/api/users/hello?name=John", None).await;
    assert_eq!(get.status, 200);
    assert!(get.headers.contains("content-type: application/json"));
    assert_eq!(get.body, r#"{"message":"Hello John"}"#);

    let post = http(addr, "POST", "/api/users/hello", Some(r#"{"name":"John"}"#)).await;
    assert_eq!(post.status, 200);
    assert_eq!(post.body, r#"{"message":"Hello John"}"#);

    let missing = http(addr, "GET", "/nope", None).await;
    assert_eq!(missing.status, 404);
    assert!(
        missing
            .headers
            .contains("content-type: application/problem+json")
    );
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
    assert!(TcpStream::connect(addr).await.is_err());
    assert_eq!(*stopped.lock().unwrap(), vec!["user-store"]);
}

#[tokio::test]
async fn sync_run_inside_a_runtime_returns_a_clear_error() {
    let dir = TempDir::new("nested");
    let server = test_server(&dir);
    let Err(error) = server.run() else {
        panic!("nested runtime is rejected");
    };
    assert!(matches!(error, ServerError::NestedRuntime), "{error}");
    assert!(error.to_string().contains("run_async"), "{error}");
}

#[test]
fn sync_run_owns_its_runtime() {
    let dir = TempDir::new("sync");
    let mut server = test_server(&dir);
    server.shutdown_signal(async {
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let handle = std::thread::spawn(move || server.run());
    let result = handle.join().expect("run does not panic");
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn run_async_uses_the_callers_runtime() {
    let dir = TempDir::new("async");
    let mut server = test_server(&dir);
    server.shutdown_signal(async {
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let result = tokio::time::timeout(Duration::from_secs(10), server.run_async())
        .await
        .expect("server stops");
    assert!(result.is_ok(), "{result:?}");
}
