use axum::body::Body;
use bytes::Bytes;
use futures::stream;
use http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tower::ServiceExt;
use unvs::web::ByteStream;
use unvs::web::di::BoxFuture;
use unvs::web::file::ByteRange;
use unvs::web::prelude::*;
use unvs::web::{Application, FileSource, StreamFile};

const CONTENT: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

#[derive(Default)]
#[injectable]
pub struct Probe {
    #[no_inject]
    opens: AtomicUsize,
    #[no_inject]
    dropped: Arc<AtomicBool>,
    #[no_inject]
    directory: std::sync::Mutex<Option<PathBuf>>,
}

struct CountingSource {
    probe: Arc<Probe>,
}

impl FileSource for CountingSource {
    fn len(&self) -> Option<u64> {
        Some(CONTENT.len() as u64)
    }

    fn file_name(&self) -> Option<&str> {
        Some("counted.txt")
    }

    fn supports_ranges(&self) -> bool {
        true
    }

    fn open(
        self: Box<Self>,
        range: Option<ByteRange>,
    ) -> BoxFuture<'static, io::Result<ByteStream>> {
        Box::pin(async move {
            self.probe.opens.fetch_add(1, Ordering::SeqCst);
            let (start, end) = range.map_or((0, CONTENT.len() - 1), |r| {
                (r.start as usize, r.end as usize)
            });
            let stream: ByteStream = Box::pin(stream::iter(vec![Ok(Bytes::from_static(
                &CONTENT[start..=end],
            ))]));
            Ok(stream)
        })
    }
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[controller("/files")]
pub struct FilesController {
    probe: Arc<Probe>,
}

#[routes]
impl FilesController {
    #[route(path = "/memory", methods = [GET])]
    pub async fn memory(&self) -> FileResponse {
        FileResponse::download(MemoryFile::new(CONTENT).with_name("report.txt"))
    }

    #[route(path = "/inline", methods = [GET])]
    pub async fn inline(&self) -> FileResponse {
        FileResponse::inline(MemoryFile::new(b"%PDF-1.7".as_slice())).with_file_name("doc.pdf")
    }

    #[route(path = "/unicode", methods = [GET])]
    pub async fn unicode(&self) -> FileResponse {
        FileResponse::download(MemoryFile::new(CONTENT))
            .with_file_name("Отчёт \"2026\".csv")
            .with_content_type("text/csv; charset=utf-8")
    }

    #[route(path = "/counted", methods = [GET])]
    pub async fn counted(&self) -> FileResponse {
        FileResponse::download(CountingSource {
            probe: Arc::clone(&self.probe),
        })
    }

    #[route(path = "/stream", methods = [GET])]
    pub async fn streamed(&self) -> FileResponse {
        let chunks = CONTENT
            .chunks(10)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect::<Vec<_>>();
        FileResponse::download(StreamFile::new(stream::iter(chunks), None).with_name("s.bin"))
    }

    #[route(path = "/broken", methods = [GET])]
    pub async fn broken(&self) -> FileResponse {
        let chunks: Vec<io::Result<Bytes>> = vec![
            Ok(Bytes::from_static(b"first chunk")),
            Err(io::Error::other("disk vanished")),
        ];
        FileResponse::download(
            StreamFile::new(stream::iter(chunks), Some(1000)).with_name("broken.bin"),
        )
    }

    #[route(path = "/endless", methods = [GET])]
    pub async fn endless(&self) -> FileResponse {
        let flag = DropFlag(Arc::clone(&self.probe.dropped));
        let chunks = stream::unfold(flag, |flag| async move {
            tokio::time::sleep(Duration::from_millis(1)).await;
            Some((Ok(Bytes::from(vec![0u8; 1024])), flag))
        });
        FileResponse::download(StreamFile::new(chunks, None).with_name("endless.bin"))
    }

    #[route(path = "/local/{name}", methods = [GET])]
    pub async fn local(&self, name: String) -> Result<FileResponse, AppError> {
        let directory = self
            .probe
            .directory
            .lock()
            .expect("dir")
            .clone()
            .expect("dir");
        let file = LocalFile::open_in(&directory, &name)
            .await
            .map_err(|_| AppError::not_found("no such file"))?;
        Ok(FileResponse::download(file))
    }
}

async fn app() -> Application {
    let mut server = Server::new("127.0.0.1", 0);
    provide!(server, Probe);
    server.add_controller::<FilesController>();
    server.build().await.expect("application")
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: header::HeaderName) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    }
}

async fn send(app: &Application, method: Method, uri: &str, headers: &[(&str, &str)]) -> Reply {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::empty()).expect("request");
    let Ok(response) = app.router().oneshot(request).await;
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("body").to_bytes().to_vec();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

#[tokio::test]
async fn downloads_carry_safe_headers_and_bytes() {
    let app = app().await;
    let reply = send(&app, Method::GET, "/files/memory", &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, CONTENT);
    assert_eq!(
        reply.header(header::CONTENT_LENGTH),
        CONTENT.len().to_string()
    );
    assert_eq!(
        reply.header(header::CONTENT_TYPE),
        "text/plain; charset=utf-8"
    );
    assert_eq!(reply.header(header::ACCEPT_RANGES), "bytes");
    assert_eq!(reply.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert!(
        reply
            .header(header::CONTENT_DISPOSITION)
            .starts_with("attachment; filename=\"report.txt\"")
    );
    let reply = send(&app, Method::GET, "/files/inline", &[]).await;
    assert_eq!(reply.header(header::CONTENT_TYPE), "application/pdf");
    assert!(
        reply
            .header(header::CONTENT_DISPOSITION)
            .starts_with("inline; filename=\"doc.pdf\"")
    );
    let reply = send(&app, Method::GET, "/files/unicode", &[]).await;
    assert_eq!(
        reply.header(header::CONTENT_TYPE),
        "text/csv; charset=utf-8"
    );
    let disposition = reply.header(header::CONTENT_DISPOSITION);
    assert!(
        disposition.starts_with("attachment; filename=\""),
        "{disposition}"
    );
    assert!(
        disposition.contains("filename*=UTF-8''%D0%9E%D1%82%D1%87%D1%91%D1%82"),
        "{disposition}"
    );
    let ascii = disposition
        .split("filename=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("ascii fallback");
    assert!(ascii.is_ascii() && !ascii.contains('\\'), "{disposition}");
}

#[tokio::test]
async fn head_sends_headers_without_opening_the_source() {
    let app = app().await;
    let probe = app.graph().get::<Probe>().expect("probe");
    let reply = send(&app, Method::HEAD, "/files/counted", &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());
    assert_eq!(
        reply.header(header::CONTENT_LENGTH),
        CONTENT.len().to_string()
    );
    assert_eq!(probe.opens.load(Ordering::SeqCst), 0);
    let reply = send(&app, Method::GET, "/files/counted", &[]).await;
    assert_eq!(reply.body, CONTENT);
    assert_eq!(probe.opens.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn single_ranges_return_206_and_bad_ranges_return_416() {
    let app = app().await;
    for (range, expected, content_range) in [
        ("bytes=0-3", &CONTENT[0..4], "bytes 0-3/36"),
        ("bytes=10-", &CONTENT[10..], "bytes 10-35/36"),
        ("bytes=-5", &CONTENT[31..], "bytes 31-35/36"),
        ("bytes=30-999", &CONTENT[30..], "bytes 30-35/36"),
    ] {
        for uri in ["/files/memory", "/files/counted"] {
            let reply = send(&app, Method::GET, uri, &[("range", range)]).await;
            assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT, "{uri} {range}");
            assert_eq!(reply.body, expected, "{uri} {range}");
            assert_eq!(reply.header(header::CONTENT_RANGE), content_range);
            assert_eq!(
                reply.header(header::CONTENT_LENGTH),
                expected.len().to_string()
            );
        }
    }
    for range in ["bytes=36-", "bytes=100-200", "bytes=-0"] {
        let reply = send(&app, Method::GET, "/files/memory", &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
        assert_eq!(reply.header(header::CONTENT_RANGE), "bytes */36");
        let problem: serde_json::Value = serde_json::from_slice(&reply.body).expect("problem");
        assert!(
            problem["type"]
                .as_str()
                .unwrap_or_default()
                .ends_with("range-not-satisfiable")
        );
    }
    for range in ["bytes=0-1,4-5", "items=0-3", "bytes=5-2", "bytes=x-y"] {
        let reply = send(&app, Method::GET, "/files/memory", &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::OK, "{range}");
        assert_eq!(reply.body, CONTENT, "{range}");
    }
    let reply = send(
        &app,
        Method::GET,
        "/files/memory",
        &[("range", "bytes=0-3"), ("if-range", "\"stale-etag\"")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, CONTENT);
}

#[tokio::test]
async fn non_seekable_streams_ignore_ranges() {
    let app = app().await;
    let reply = send(
        &app,
        Method::GET,
        "/files/stream",
        &[("range", "bytes=0-3")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, CONTENT);
    assert_eq!(reply.header(header::ACCEPT_RANGES), "none");
    assert!(reply.headers.get(header::CONTENT_LENGTH).is_none());
    assert_eq!(
        reply.header(header::CONTENT_TYPE),
        "application/octet-stream"
    );
}

#[tokio::test]
async fn local_files_stream_with_ranges_and_refuse_traversal() {
    let app = app().await;
    let directory = std::env::temp_dir().join(format!("fw-file-tests-{}", std::process::id()));
    tokio::fs::create_dir_all(&directory).await.expect("dir");
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    tokio::fs::write(directory.join("big.bin"), &big)
        .await
        .expect("write");
    tokio::fs::write(directory.join("..secret"), b"no")
        .await
        .expect("write");
    *app.graph()
        .get::<Probe>()
        .expect("probe")
        .directory
        .lock()
        .expect("dir") = Some(directory.clone());
    let reply = send(&app, Method::GET, "/files/local/big.bin", &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, big);
    assert_eq!(reply.header(header::CONTENT_LENGTH), "300000");
    let reply = send(
        &app,
        Method::GET,
        "/files/local/big.bin",
        &[("range", "bytes=100000-100009")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(reply.body, &big[100_000..100_010]);
    for name in ["..%2Fbig.bin", "..secret", "%2E%2E", "missing.bin"] {
        let reply = send(&app, Method::GET, &format!("/files/local/{name}"), &[]).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{name}");
    }
    let _ = tokio::fs::remove_dir_all(&directory).await;
}

#[tokio::test]
async fn failures_after_headers_abort_the_body() {
    let app = app().await;
    let request = Request::get("/files/broken")
        .body(Body::empty())
        .expect("request");
    let Ok(response) = app.router().oneshot(request).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "1000");
    let result = response.into_body().collect().await;
    assert!(
        result.is_err(),
        "a truncated download must not look complete"
    );
}

#[tokio::test]
async fn dropping_the_response_drops_the_source_stream() {
    let app = app().await;
    let probe = app.graph().get::<Probe>().expect("probe");
    let request = Request::get("/files/endless")
        .body(Body::empty())
        .expect("request");
    let Ok(response) = app.router().oneshot(request).await;
    let mut body = response.into_body();
    let mut received = 0;
    while received < 8 * 1024 {
        let frame = body.frame().await.expect("frame").expect("data");
        received += frame.into_data().map(|d| d.len()).unwrap_or_default();
    }
    assert!(!probe.dropped.load(Ordering::SeqCst));
    drop(body);
    assert!(probe.dropped.load(Ordering::SeqCst));
}
