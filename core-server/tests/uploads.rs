mod support;

use axum::body::Body;
use bytes::Bytes;
use futures::stream;
use http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tower::ServiceExt;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{self, AuthError};
use unvs::web::{Application, UploadScanner, UploadSettings, UploadStats};

const BOUNDARY: &str = "fw-test-boundary-7MA4YWxkTrZu0gW";

#[dto(input)]
pub struct DocumentInfo {
    pub title: String,
    pub owner: Owner,
}

#[dto(input)]
pub struct Owner {
    pub id: u32,
    pub tags: Vec<String>,
}

#[dto(output)]
pub struct UploadSummary {
    pub title: String,
    pub owner_id: u32,
    pub tags: Vec<String>,
    pub files: Vec<FileSummary>,
}

#[dto(output)]
pub struct FileSummary {
    pub field: String,
    pub original: Option<String>,
    pub name: Option<String>,
    pub content_type: String,
    pub size: u64,
    pub prefix: String,
}

#[derive(Default)]
#[injectable]
pub struct SavedDirectory(#[no_inject] std::sync::Mutex<Option<PathBuf>>);

#[controller("/api/uploads")]
pub struct UploadController {
    saved: Arc<SavedDirectory>,
}

#[routes]
impl UploadController {
    #[route(path = "/documents", methods = [POST])]
    #[upload(
        attachments(required = true, max_count = 3, max_size = "64KB", extensions = ["pdf", "txt"], media_types = ["application/pdf", "text/*"]),
        thumbnail(max_count = 1, max_size = "1KB", media_types = ["image/*"])
    )]
    pub async fn create_document(
        &self,
        input: UploadRequest<DocumentInfo>,
    ) -> Result<UploadSummary, AppError> {
        let mut files = Vec::new();
        for file in input.files.iter() {
            let prefix = file.read_prefix(4).await?;
            files.push(FileSummary {
                field: file.field_name().to_owned(),
                original: file.original_file_name().map(str::to_owned),
                name: file.file_name().map(str::to_owned),
                content_type: file.content_type().to_owned(),
                size: file.size(),
                prefix: String::from_utf8_lossy(&prefix).into_owned(),
            });
        }
        Ok(UploadSummary {
            title: input.data.title,
            owner_id: input.data.owner.id,
            tags: input.data.owner.tags,
            files,
        })
    }

    #[route(path = "/raw", methods = [POST])]
    #[upload(file(required = true, max_size = "8MB"))]
    pub async fn raw(&self, input: UploadRequest) -> Result<String, AppError> {
        let file = input.files.require("file")?;
        let bytes = file.bytes().await?;
        Ok(format!("{}:{}", bytes.len(), file.size()))
    }

    #[route(path = "/batch", methods = [POST])]
    #[upload(data = "items", files(min_count = 2, max_count = 4))]
    pub async fn batch(&self, input: UploadRequest<Vec<u32>>) -> Result<String, AppError> {
        Ok(format!(
            "{}:{}:{}",
            input.data.iter().sum::<u32>(),
            input.files.count("files"),
            input.files.total_size()
        ))
    }

    #[route(path = "/optional", methods = [POST])]
    #[upload(file(max_count = 1))]
    pub async fn optional(&self, input: UploadRequest<Option<DocumentInfo>>) -> String {
        format!(
            "{}:{}",
            input.data.map(|d| d.title).unwrap_or_default(),
            input.files.is_empty()
        )
    }

    #[route(path = "/save", methods = [POST])]
    #[upload(file(required = true))]
    pub async fn save(&self, input: UploadRequest) -> Result<String, AppError> {
        let directory = self.saved.0.lock().expect("dir").clone().expect("dir");
        let file = input.files.require("file")?;
        let name = file.file_name().unwrap_or("upload.bin").to_owned();
        let path = file.save_to(&directory, &name).await?;
        Ok(path
            .strip_prefix(&directory)
            .expect("inside")
            .display()
            .to_string())
    }

    #[route(path = "/slow", methods = [POST])]
    #[upload(file(required = true))]
    pub async fn slow(&self, input: UploadRequest) -> String {
        tokio::time::sleep(Duration::from_secs(30)).await;
        input.files.total_count().to_string()
    }
}

struct MockAuthentication;

impl AuthenticationProvider for MockAuthentication {
    fn authenticate<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>> {
        Box::pin(async move {
            match security::bearer_token(context)? {
                "writer" => Ok(AuthenticatedIdentity::new("writer", "mock")
                    .with_claim("permissions", json!(["secure_upload.create"]))),
                "reader" => Ok(AuthenticatedIdentity::new("reader", "mock")
                    .with_claim("permissions", json!(["secure_upload.read"]))),
                _ => Err(AuthError::InvalidToken("unknown token").into()),
            }
        })
    }
}

#[auth_policy]
struct Bearer {
    provider: Arc<dyn AuthenticationProvider>,
}

impl Bearer {
    async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[controller("/api/secure-uploads")]
#[authorize(Bearer)]
pub struct SecureUploadController;

#[routes]
impl SecureUploadController {
    #[route(path = "/", methods = [POST])]
    #[privileges]
    #[upload(file(required = true))]
    pub async fn create(&self, input: UploadRequest) -> String {
        input.files.total_size().to_string()
    }
}

#[derive(Default)]
#[injectable]
pub struct RejectEicar(#[no_inject] AtomicUsize);

impl UploadScanner for RejectEicar {
    fn scan<'a>(&'a self, file: &'a UploadFile) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            let prefix = file.read_prefix(5).await?;
            if prefix.as_ref() == b"EICAR" {
                return Err(AppError::from_status(StatusCode::UNPROCESSABLE_ENTITY));
            }
            Ok(())
        })
    }
}

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("fw-upload-tests-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn settings(name: &str) -> UploadSettings {
    UploadSettings {
        temp_dir: temp_root(name),
        max_request_size: 32 * 1024 * 1024,
        max_file_size: 16 * 1024 * 1024,
        max_files: 8,
        max_json_size: 4 * 1024,
        timeout: Duration::from_secs(10),
        ..UploadSettings::default()
    }
}

async fn app_with(settings: UploadSettings) -> Application {
    let mut server = Server::new("127.0.0.1", 0);
    server
        .instance::<dyn AuthorizationProvider>(Arc::new(support::ClaimsAuthorization::new()))
        .instance::<dyn AuthenticationProvider>(Arc::new(MockAuthentication))
        .upload_settings(settings)
        .upload_scanner::<RejectEicar>();
    provide!(server, Bearer, SavedDirectory);
    server
        .add_controller::<UploadController>()
        .add_controller::<SecureUploadController>();
    server.build().await.expect("application")
}

async fn app(name: &str) -> Application {
    app_with(settings(name)).await
}

enum Part<'a> {
    Json(&'a str, &'a str),
    File(&'a str, &'a str, &'a str, &'a [u8]),
    Text(&'a str, &'a str),
}

fn multipart(parts: &[Part<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    for part in parts {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        match part {
            Part::Json(name, json) => {
                body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"\r\nContent-Type: application/json\r\n\r\n{json}"
                    )
                    .as_bytes(),
                );
            }
            Part::File(name, file_name, content_type, data) => {
                body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body.extend_from_slice(data);
            }
            Part::Text(name, value) => {
                body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}")
                        .as_bytes(),
                );
            }
        }
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

fn upload_request(uri: &str, token: Option<&str>, body: Body) -> Request<Body> {
    let mut request = Request::builder().method(Method::POST).uri(uri).header(
        header::CONTENT_TYPE,
        format!("multipart/form-data; boundary={BOUNDARY}"),
    );
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(body).expect("request")
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn problem_type(&self) -> String {
        self.json()["type"].as_str().unwrap_or_default().to_owned()
    }
}

async fn send(app: &Application, request: Request<Body>) -> Reply {
    let Ok(response) = app.router().oneshot(request).await;
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("body").to_bytes().to_vec();
    Reply {
        status: parts.status,
        body,
    }
}

async fn post(app: &Application, uri: &str, parts: &[Part<'_>]) -> Reply {
    send(app, upload_request(uri, None, Body::from(multipart(parts)))).await
}

async fn drained(app: &Application) -> UploadStats {
    for _ in 0..200 {
        let stats = app.upload_stats();
        if stats.temp_files == 0 && stats.temp_bytes == 0 {
            return stats;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    app.upload_stats()
}

async fn directory_is_empty(path: &Path) -> bool {
    for _ in 0..200 {
        let mut entries = tokio::fs::read_dir(path).await.expect("temp dir");
        if entries.next_entry().await.expect("entry").is_none() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

const INFO: &str = r#"{"title":"Quarterly","owner":{"id":7,"tags":["finance","q3"]}}"#;

#[tokio::test]
async fn files_and_nested_json_data_arrive_together_and_temp_files_are_removed() {
    let settings = settings("success");
    let temp_dir = settings.temp_dir.clone();
    let app = app_with(settings).await;
    let reply = post(
        &app,
        "/api/uploads/documents",
        &[
            Part::Json("data", INFO),
            Part::File(
                "attachments",
                "report.pdf",
                "application/pdf",
                b"%PDF-1.7 body",
            ),
            Part::File("attachments", "notes.txt", "text/plain", b"note text"),
            Part::File("thumbnail", "thumb.png", "image/png", b"\x89PNG...."),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["title"], "Quarterly");
    assert_eq!(body["owner_id"], 7);
    assert_eq!(body["tags"], json!(["finance", "q3"]));
    let files = body["files"].as_array().expect("files");
    assert_eq!(files.len(), 3);
    assert_eq!(files[0]["field"], "attachments");
    assert_eq!(files[0]["original"], "report.pdf");
    assert_eq!(files[0]["size"], 13);
    assert_eq!(files[0]["prefix"], "%PDF");
    assert_eq!(files[1]["content_type"], "text/plain");
    assert_eq!(files[2]["field"], "thumbnail");
    let stats = drained(&app).await;
    assert_eq!(stats, UploadStats::default());
    assert!(directory_is_empty(&temp_dir).await);
}

#[tokio::test]
async fn unit_vec_and_optional_data_shapes_bind() {
    let app = app("shapes").await;
    let reply = post(
        &app,
        "/api/uploads/raw",
        &[Part::File(
            "file",
            "a.bin",
            "application/octet-stream",
            &[1, 2, 3, 4, 5],
        )],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json(), json!("5:5"));
    let reply = post(
        &app,
        "/api/uploads/batch",
        &[
            Part::Json("items", "[1,2,3]"),
            Part::File("files", "a.txt", "text/plain", b"aa"),
            Part::File("files", "b.txt", "text/plain", b"bbb"),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json(), json!("6:2:5"));
    let reply = post(&app, "/api/uploads/optional", &[]).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json(), json!(":true"));
    let reply = post(&app, "/api/uploads/optional", &[Part::Json("data", INFO)]).await;
    assert_eq!(reply.json(), json!("Quarterly:true"));
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn every_rule_violation_maps_to_its_problem_type() {
    let app = app("rules").await;
    let pdf = Part::File("attachments", "a.pdf", "application/pdf", b"%PDF");
    let large = vec![b'x'; 65 * 1024];
    let cases: Vec<(Vec<Part<'_>>, StatusCode, &str)> = vec![
        (
            vec![Part::Json("data", INFO)],
            StatusCode::UNPROCESSABLE_ENTITY,
            "upload-rejected",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "a.pdf", "application/pdf", b"1"),
                Part::File("attachments", "b.pdf", "application/pdf", b"2"),
                Part::File("attachments", "c.pdf", "application/pdf", b"3"),
                Part::File("attachments", "d.pdf", "application/pdf", b"4"),
            ],
            StatusCode::UNPROCESSABLE_ENTITY,
            "upload-rejected",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "big.pdf", "application/pdf", &large),
            ],
            StatusCode::PAYLOAD_TOO_LARGE,
            "file-too-large",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "run.exe", "application/pdf", b"MZ"),
            ],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported-file-type",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "a.pdf", "application/zip", b"PK"),
            ],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported-file-type",
        ),
        (
            vec![
                Part::Json("data", INFO),
                pdf,
                Part::File("unknown", "x.pdf", "application/pdf", b"1"),
            ],
            StatusCode::UNPROCESSABLE_ENTITY,
            "upload-rejected",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "a.pdf", "application/pdf", b"%PDF"),
                Part::Text("attachments", "not a file"),
            ],
            StatusCode::UNPROCESSABLE_ENTITY,
            "upload-rejected",
        ),
        (
            vec![
                Part::Json("data", "{\"title\":"),
                Part::File("attachments", "a.pdf", "application/pdf", b"%PDF"),
            ],
            StatusCode::BAD_REQUEST,
            "malformed-json",
        ),
        (
            vec![
                Part::Json("data", "{\"title\":5}"),
                Part::File("attachments", "a.pdf", "application/pdf", b"%PDF"),
            ],
            StatusCode::UNPROCESSABLE_ENTITY,
            "",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::Json("data", INFO),
                Part::File("attachments", "a.pdf", "application/pdf", b"%PDF"),
            ],
            StatusCode::BAD_REQUEST,
            "malformed-multipart",
        ),
        (
            vec![Part::File(
                "attachments",
                "a.pdf",
                "application/pdf",
                b"%PDF",
            )],
            StatusCode::UNPROCESSABLE_ENTITY,
            "",
        ),
        (
            vec![
                Part::Json("data", INFO),
                Part::File("attachments", "a.pdf", "application/pdf", b"%PDF"),
                Part::File("thumbnail", "t.png", "image/png", &large[..2048]),
            ],
            StatusCode::PAYLOAD_TOO_LARGE,
            "file-too-large",
        ),
    ];
    for (index, (parts, status, kind)) in cases.into_iter().enumerate() {
        let reply = post(&app, "/api/uploads/documents", &parts).await;
        assert_eq!(reply.status, status, "case {index}: {}", reply.text());
        assert!(
            reply.problem_type().ends_with(kind),
            "case {index}: {}",
            reply.text()
        );
        assert_eq!(
            reply.json()["status"],
            json!(status.as_u16()),
            "case {index}"
        );
    }
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn transport_errors_are_rejected_before_handlers() {
    let app = app("transport").await;
    let request = Request::post("/api/uploads/raw")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .expect("request");
    let reply = send(&app, request).await;
    assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let request = Request::post("/api/uploads/raw")
        .header(header::CONTENT_TYPE, "multipart/form-data")
        .body(Body::from("x"))
        .expect("request");
    let reply = send(&app, request).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    let body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\nunterminated"
    );
    let reply = send(
        &app,
        upload_request("/api/uploads/raw", None, Body::from(body)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.problem_type().ends_with("malformed-multipart"));
    let huge_header = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n\r\nx\r\n--{BOUNDARY}--\r\n",
        "a".repeat(64 * 1024)
    );
    let reply = send(
        &app,
        upload_request("/api/uploads/raw", None, Body::from(huge_header)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    let mut request = upload_request("/api/uploads/raw", None, Body::empty());
    request
        .headers_mut()
        .insert(header::CONTENT_LENGTH, (1u64 << 40).into());
    let reply = send(&app, request).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn too_many_files_in_total_is_rejected() {
    let mut settings = settings("total");
    settings.max_files = 2;
    let app = app_with(settings).await;
    let reply = post(
        &app,
        "/api/uploads/batch",
        &[
            Part::Json("items", "[1]"),
            Part::File("files", "a.txt", "text/plain", b"a"),
            Part::File("files", "b.txt", "text/plain", b"b"),
            Part::File("files", "c.txt", "text/plain", b"c"),
        ],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        reply.text()
    );
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn temp_quota_exhaustion_is_a_503() {
    let mut settings = settings("quota");
    settings.temp_quota = 1024;
    let app = app_with(settings).await;
    let data = vec![b'q'; 4096];
    let reply = post(
        &app,
        "/api/uploads/raw",
        &[Part::File(
            "file",
            "q.bin",
            "application/octet-stream",
            &data,
        )],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        reply.text()
    );
    assert!(reply.problem_type().ends_with("upload-capacity-exhausted"));
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn hostile_file_names_are_sanitized_and_saving_stays_inside_the_directory() {
    let app = app("names").await;
    let target = temp_root("names-target");
    tokio::fs::create_dir_all(&target).await.expect("target");
    *app.graph()
        .get::<SavedDirectory>()
        .expect("saved")
        .0
        .lock()
        .expect("dir") = Some(target.clone());
    for (hostile, expected) in [
        ("../../etc/passwd", "passwd"),
        ("..\\..\\Windows\\win.ini", "win.ini"),
        ("C:\\temp\\evil.txt", "evil.txt"),
        ("CON", "_CON"),
        ("normal name.txt", "normal name.txt"),
    ] {
        let reply = post(
            &app,
            "/api/uploads/save",
            &[Part::File("file", hostile, "text/plain", b"payload")],
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{hostile}: {}", reply.text());
        let saved = reply.json().as_str().expect("path").to_owned();
        assert!(!saved.contains(".."), "{hostile} -> {saved}");
        assert!(
            saved == expected || saved.ends_with(expected),
            "{hostile} -> {saved}"
        );
        assert!(target.join(&saved).is_file());
    }
    let reply = post(
        &app,
        "/api/uploads/save",
        &[Part::File(
            "file",
            "normal name.txt",
            "text/plain",
            b"again",
        )],
    )
    .await;
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.text());
    let _ = tokio::fs::remove_dir_all(&target).await;
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn scanner_runs_on_every_file_and_can_reject() {
    let app = app("scanner").await;
    let reply = post(
        &app,
        "/api/uploads/raw",
        &[Part::File("file", "eicar.txt", "text/plain", b"EICAR-TEST")],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        reply.text()
    );
    let reply = post(
        &app,
        "/api/uploads/raw",
        &[Part::File("file", "clean.txt", "text/plain", b"clean")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let scans = app
        .graph()
        .get::<RejectEicar>()
        .expect("scanner")
        .0
        .load(Ordering::SeqCst);
    assert_eq!(scans, 2);
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn authentication_and_privileges_run_before_the_multipart_body_is_read() {
    let app = app("auth").await;
    for (token, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("bogus"), StatusCode::UNAUTHORIZED),
        (Some("reader"), StatusCode::FORBIDDEN),
    ] {
        let polled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&polled);
        let body = multipart(&[Part::File("file", "a.txt", "text/plain", b"abc")]);
        let stream = stream::once(async move {
            flag.store(true, Ordering::SeqCst);
            Ok::<_, io::Error>(Bytes::from(body))
        });
        let request = upload_request("/api/secure-uploads", token, Body::from_stream(stream));
        let reply = send(&app, request).await;
        assert_eq!(reply.status, status, "{token:?}: {}", reply.text());
        assert!(!polled.load(Ordering::SeqCst), "{token:?} read the body");
    }
    let reply = send(
        &app,
        upload_request(
            "/api/secure-uploads",
            Some("writer"),
            Body::from(multipart(&[Part::File(
                "file",
                "a.txt",
                "text/plain",
                b"abc",
            )])),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.json(), json!("3"));
}

#[tokio::test]
async fn failed_and_cancelled_uploads_leave_no_temp_files() {
    let settings = settings("cancel");
    let temp_dir = settings.temp_dir.clone();
    let app = app_with(settings).await;
    let head = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"big.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    let chunks: Vec<Result<Bytes, io::Error>> = vec![
        Ok(Bytes::from(head.clone())),
        Ok(Bytes::from(vec![7u8; 256 * 1024])),
        Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "client went away",
        )),
    ];
    let request = upload_request(
        "/api/uploads/raw",
        None,
        Body::from_stream(stream::iter(chunks)),
    );
    let reply = send(&app, request).await;
    assert!(reply.status.is_client_error(), "{}", reply.status);
    assert_eq!(drained(&app).await, UploadStats::default());

    let (sender, receiver) = futures::channel::mpsc::unbounded::<Result<Bytes, io::Error>>();
    sender.unbounded_send(Ok(Bytes::from(head))).expect("send");
    sender
        .unbounded_send(Ok(Bytes::from(vec![9u8; 128 * 1024])))
        .expect("send");
    let router = app.router();
    let pending = tokio::spawn(async move {
        let request = upload_request("/api/uploads/raw", None, Body::from_stream(receiver));
        router.oneshot(request).await
    });
    for _ in 0..200 {
        if app.upload_stats().temp_files > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(app.upload_stats().temp_files, 1);
    pending.abort();
    let _ = pending.await;
    drop(sender);
    assert_eq!(drained(&app).await, UploadStats::default());

    let body = multipart(&[Part::File(
        "file",
        "a.bin",
        "application/octet-stream",
        b"slow",
    )]);
    let router = app.router();
    let slow = tokio::spawn(async move {
        router
            .oneshot(upload_request("/api/uploads/slow", None, Body::from(body)))
            .await
    });
    for _ in 0..200 {
        if app.upload_stats().temp_files > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    slow.abort();
    let _ = slow.await;
    assert_eq!(drained(&app).await, UploadStats::default());
    assert!(directory_is_empty(&temp_dir).await);
}

#[tokio::test]
async fn upload_timeout_is_a_408() {
    let mut settings = settings("timeout");
    settings.timeout = Duration::from_millis(100);
    let app = app_with(settings).await;
    let head = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"t.bin\"\r\n\r\nabc"
    );
    let (sender, receiver) = futures::channel::mpsc::unbounded::<Result<Bytes, io::Error>>();
    sender.unbounded_send(Ok(Bytes::from(head))).expect("send");
    let reply = send(
        &app,
        upload_request("/api/uploads/raw", None, Body::from_stream(receiver)),
    )
    .await;
    drop(sender);
    assert_eq!(
        reply.status,
        StatusCode::REQUEST_TIMEOUT,
        "{}",
        reply.text()
    );
    assert!(reply.problem_type().ends_with("upload-timeout"));
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn concurrent_large_uploads_stream_to_disk() {
    let app = app("concurrent").await;
    let data = Bytes::from(vec![42u8; 4 * 1024 * 1024]);
    let mut tasks = Vec::new();
    for index in 0..16 {
        let router = app.router();
        let data = data.clone();
        tasks.push(tokio::spawn(async move {
            let head = format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{index}.bin\"\r\n\r\n"
            );
            let chunks: Vec<Result<Bytes, io::Error>> = std::iter::once(Ok(Bytes::from(head)))
                .chain(
                    data.chunks(64 * 1024)
                        .map(|c| Ok(Bytes::copy_from_slice(c))),
                )
                .chain(std::iter::once(Ok(Bytes::from(format!("\r\n--{BOUNDARY}--\r\n")))))
                .collect();
            let request = upload_request(
                "/api/uploads/raw",
                None,
                Body::from_stream(stream::iter(chunks)),
            );
            let Ok(response) = router.oneshot(request).await;
            let status = response.status();
            let body = response.into_body().collect().await.expect("body").to_bytes();
            (status, body)
        }));
    }
    for task in tasks {
        let (status, body) = task.await.expect("task");
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        assert_eq!(body.as_ref(), b"\"4194304:4194304\"");
    }
    assert_eq!(drained(&app).await, UploadStats::default());
}

#[tokio::test]
async fn upload_routes_are_marked_in_the_route_table() {
    let app = app("table").await;
    let route = app
        .routes()
        .iter()
        .find(|r| r.path == "/api/uploads/documents")
        .expect("route");
    assert_eq!(route.method, Method::POST);
    assert_eq!(route.handler, "UploadController::create_document");
}
