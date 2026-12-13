use crate::problem::{ProblemDetails, types};
use crate::response::IntoApiResponse;
use crate::upload::{UploadFile, sanitize_file_name};
use axum::body::Body;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use http::{HeaderValue, Method, StatusCode, header};
use std::fmt;
use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use unvs_commons::BoxFuture;

pub type ByteStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send>>;

const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

pub trait FileSource: Send + 'static {
    fn len(&self) -> Option<u64>;

    fn file_name(&self) -> Option<&str> {
        None
    }

    fn content_type(&self) -> Option<&str> {
        None
    }

    fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }

    fn supports_ranges(&self) -> bool;

    fn open(
        self: Box<Self>,
        range: Option<ByteRange>,
    ) -> BoxFuture<'static, io::Result<ByteStream>>;
}

pub(crate) async fn file_stream(
    mut file: tokio::fs::File,
    range: Option<(u64, u64)>,
) -> io::Result<ByteStream> {
    match range {
        Some((start, end)) => {
            file.seek(SeekFrom::Start(start)).await?;
            let limited = file.take(end.saturating_sub(start) + 1);
            Ok(Box::pin(ReaderStream::with_capacity(limited, CHUNK)))
        }
        None => Ok(Box::pin(ReaderStream::with_capacity(file, CHUNK))),
    }
}

pub struct LocalFile {
    file: tokio::fs::File,
    len: u64,
    name: Option<String>,
    content_type: Option<String>,
}

impl fmt::Debug for LocalFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalFile")
            .field("len", &self.len)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl LocalFile {
    pub async fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let file = tokio::fs::File::open(path).await?;
        let metadata = file.metadata().await?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "not a regular file",
            ));
        }
        Ok(Self {
            file,
            len: metadata.len(),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
            content_type: None,
        })
    }

    pub async fn open_in(directory: impl AsRef<Path>, name: &str) -> io::Result<Self> {
        let safe = sanitize_file_name(name)
            .filter(|s| s == name && !name.contains(".."))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unsafe file name"))?;
        Self::open(directory.as_ref().join(PathBuf::from(safe))).await
    }

    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    #[must_use]
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }
}

impl FileSource for LocalFile {
    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn file_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    fn supports_ranges(&self) -> bool {
        true
    }

    fn open(
        self: Box<Self>,
        range: Option<ByteRange>,
    ) -> BoxFuture<'static, io::Result<ByteStream>> {
        Box::pin(file_stream(self.file, range.map(|r| (r.start, r.end))))
    }
}

#[derive(Debug, Clone)]
pub struct MemoryFile {
    data: Bytes,
    name: Option<String>,
    content_type: Option<String>,
}

impl MemoryFile {
    pub fn new(data: impl Into<Bytes>) -> Self {
        Self {
            data: data.into(),
            name: None,
            content_type: None,
        }
    }

    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    #[must_use]
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }
}

impl FileSource for MemoryFile {
    fn len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }

    fn file_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    fn supports_ranges(&self) -> bool {
        true
    }

    fn open(
        self: Box<Self>,
        range: Option<ByteRange>,
    ) -> BoxFuture<'static, io::Result<ByteStream>> {
        let data = match range {
            Some(r) => self.data.slice(r.start as usize..=r.end as usize),
            None => self.data,
        };
        let chunks: Vec<io::Result<Bytes>> = (0..data.len())
            .step_by(CHUNK)
            .map(|start| Ok(data.slice(start..(start + CHUNK).min(data.len()))))
            .collect();
        Box::pin(async move {
            let stream: ByteStream = Box::pin(futures_util::stream::iter(chunks));
            Ok(stream)
        })
    }
}

pub struct StreamFile {
    stream: ByteStream,
    len: Option<u64>,
    name: Option<String>,
    content_type: Option<String>,
}

impl fmt::Debug for StreamFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamFile")
            .field("len", &self.len)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl StreamFile {
    pub fn new<S>(stream: S, len: Option<u64>) -> Self
    where
        S: Stream<Item = io::Result<Bytes>> + Send + 'static,
    {
        Self {
            stream: Box::pin(stream),
            len,
            name: None,
            content_type: None,
        }
    }

    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    #[must_use]
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }
}

impl FileSource for StreamFile {
    fn len(&self) -> Option<u64> {
        self.len
    }

    fn file_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    fn supports_ranges(&self) -> bool {
        false
    }

    fn open(self: Box<Self>, _: Option<ByteRange>) -> BoxFuture<'static, io::Result<ByteStream>> {
        Box::pin(std::future::ready(Ok(self.stream)))
    }
}

impl FileSource for UploadFile {
    fn len(&self) -> Option<u64> {
        Some(self.size())
    }

    fn file_name(&self) -> Option<&str> {
        UploadFile::file_name(self)
    }

    fn content_type(&self) -> Option<&str> {
        Some(UploadFile::content_type(self))
    }

    fn supports_ranges(&self) -> bool {
        true
    }

    fn open(
        self: Box<Self>,
        range: Option<ByteRange>,
    ) -> BoxFuture<'static, io::Result<ByteStream>> {
        Box::pin(async move {
            let file = tokio::fs::File::open(self.temp_path()).await?;
            let stream = file_stream(file, range.map(|r| (r.start, r.end))).await?;
            let keep = *self;
            let guarded: ByteStream = Box::pin(stream.map(move |item| {
                let _ = &keep;
                item
            }));
            Ok(guarded)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Attachment,
    Inline,
}

pub struct FileResponse {
    source: Box<dyn FileSource>,
    disposition: Disposition,
    file_name: Option<String>,
    content_type: Option<String>,
}

impl fmt::Debug for FileResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileResponse")
            .field("disposition", &self.disposition)
            .field("file_name", &self.effective_name())
            .field("len", &self.source.len())
            .finish_non_exhaustive()
    }
}

impl FileResponse {
    pub fn download(file: impl FileSource) -> Self {
        Self::new(Box::new(file), Disposition::Attachment)
    }

    pub fn inline(file: impl FileSource) -> Self {
        Self::new(Box::new(file), Disposition::Inline)
    }

    pub fn new(source: Box<dyn FileSource>, disposition: Disposition) -> Self {
        Self {
            source,
            disposition,
            file_name: None,
            content_type: None,
        }
    }

    #[must_use]
    pub fn with_file_name(mut self, name: impl Into<String>) -> Self {
        self.file_name = Some(name.into());
        self
    }

    #[must_use]
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }

    pub fn disposition(&self) -> Disposition {
        self.disposition
    }

    pub fn len(&self) -> Option<u64> {
        self.source.len()
    }

    pub fn is_empty(&self) -> bool {
        self.source.len() == Some(0)
    }

    fn effective_name(&self) -> Option<String> {
        self.file_name
            .as_deref()
            .or_else(|| self.source.file_name())
            .and_then(sanitize_file_name)
    }

    fn effective_content_type(&self, name: Option<&str>) -> String {
        self.content_type
            .clone()
            .or_else(|| self.source.content_type().map(str::to_owned))
            .unwrap_or_else(|| guess_content_type(name).to_owned())
    }

    fn respond(self, request: Option<RequestInfo>) -> Response {
        let name = self.effective_name();
        let content_type = self.effective_content_type(name.as_deref());
        let disposition = content_disposition(self.disposition, name.as_deref());
        let len = self.source.len();
        let ranges = self.source.supports_ranges() && len.is_some();
        let mut status = StatusCode::OK;
        let mut range = None;
        if let (Some(request), Some(total), true) = (&request, len, ranges)
            && request.method == Method::GET
            && let Some(header) = &request.range
            && request.if_range.is_none()
        {
            match parse_range(header, total) {
                RangeOutcome::Satisfiable(r) => {
                    status = StatusCode::PARTIAL_CONTENT;
                    range = Some(r);
                }
                RangeOutcome::Unsatisfiable => {
                    return unsatisfiable(total);
                }
                RangeOutcome::Ignore => {}
            }
        }
        let body_len = match (range, len) {
            (Some(r), _) => Some(r.len()),
            (None, len) => len,
        };
        let body = Body::from_stream(LazyStream::new(self.source, range));
        let mut response = Response::new(body);
        *response.status_mut() = status;
        let headers = response.headers_mut();
        if let Ok(value) = HeaderValue::from_str(&content_type) {
            headers.insert(header::CONTENT_TYPE, value);
        }
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Ok(value) = HeaderValue::from_str(&disposition) {
            headers.insert(header::CONTENT_DISPOSITION, value);
        }
        if let Some(len) = body_len {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        }
        if ranges {
            headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        } else {
            headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
        }
        if let (Some(r), Some(total)) = (range, len)
            && let Ok(value) =
                HeaderValue::from_str(&format!("bytes {}-{}/{total}", r.start, r.end))
        {
            headers.insert(header::CONTENT_RANGE, value);
        }
        response
    }
}

struct RequestInfo {
    method: Method,
    range: Option<String>,
    if_range: Option<String>,
}

fn current_request() -> Option<RequestInfo> {
    crate::context::with_current(|context| RequestInfo {
        method: context.method().clone(),
        range: context.header(header::RANGE.as_str()).map(str::to_owned),
        if_range: context.header(header::IF_RANGE.as_str()).map(str::to_owned),
    })
}

impl IntoApiResponse for FileResponse {
    fn into_api_response(self) -> Response {
        let request = current_request();
        self.respond(request)
    }
}

impl IntoResponse for FileResponse {
    fn into_response(self) -> Response {
        self.into_api_response()
    }
}

fn unsatisfiable(total: u64) -> Response {
    let mut response = ProblemDetails::from_type(&types::RANGE_NOT_SATISFIABLE)
        .with_detail(format!(
            "The requested range is outside the file, which is {total} bytes long."
        ))
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
        response.headers_mut().insert(header::CONTENT_RANGE, value);
    }
    response
}

#[derive(Debug, PartialEq, Eq)]
enum RangeOutcome {
    Satisfiable(ByteRange),
    Unsatisfiable,
    Ignore,
}

fn parse_range(header: &str, total: u64) -> RangeOutcome {
    let Some(spec) = header.trim().strip_prefix("bytes=") else {
        return RangeOutcome::Ignore;
    };
    if spec.contains(',') {
        return RangeOutcome::Ignore;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return RangeOutcome::Ignore;
    };
    let (first, last) = (first.trim(), last.trim());
    let parse = |text: &str| -> Option<u64> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    };
    match (first.is_empty(), last.is_empty()) {
        (true, true) => RangeOutcome::Ignore,
        (true, false) => {
            let Some(suffix) = parse(last) else {
                return RangeOutcome::Ignore;
            };
            if suffix == 0 || total == 0 {
                return RangeOutcome::Unsatisfiable;
            }
            let start = total.saturating_sub(suffix);
            RangeOutcome::Satisfiable(ByteRange {
                start,
                end: total - 1,
            })
        }
        (false, _) => {
            let Some(start) = parse(first) else {
                return RangeOutcome::Ignore;
            };
            let end = if last.is_empty() {
                None
            } else {
                match parse(last) {
                    Some(end) if end >= start => Some(end),
                    _ => return RangeOutcome::Ignore,
                }
            };
            if start >= total {
                return RangeOutcome::Unsatisfiable;
            }
            let end = end.map_or(total - 1, |e| e.min(total - 1));
            RangeOutcome::Satisfiable(ByteRange { start, end })
        }
    }
}

fn content_disposition(kind: Disposition, name: Option<&str>) -> String {
    let kind = match kind {
        Disposition::Attachment => "attachment",
        Disposition::Inline => "inline",
    };
    let Some(name) = name else {
        return kind.to_owned();
    };
    let fallback: String = name
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && c != '"' && c != '\\' && c != '%') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

pub fn guess_content_type(name: Option<&str>) -> &'static str {
    let extension = name
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("txt") => "text/plain; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        Some("wasm") => "application/wasm",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        _ => "application/octet-stream",
    }
}

enum LazyState {
    Pending(Box<dyn FileSource>, Option<ByteRange>),
    Opening(BoxFuture<'static, io::Result<ByteStream>>),
    Streaming(ByteStream),
    Done,
}

struct LazyStream {
    state: LazyState,
}

impl LazyStream {
    fn new(source: Box<dyn FileSource>, range: Option<ByteRange>) -> Self {
        Self {
            state: LazyState::Pending(source, range),
        }
    }

    fn fail(&mut self, error: io::Error) -> Poll<Option<io::Result<Bytes>>> {
        tracing::error!(
            kind = %error.kind(),
            "file download failed after the response headers were sent; the response is aborted"
        );
        self.state = LazyState::Done;
        Poll::Ready(Some(Err(io::Error::new(
            error.kind(),
            "the file stream failed",
        ))))
    }
}

impl Stream for LazyStream {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            match std::mem::replace(&mut self.state, LazyState::Done) {
                LazyState::Pending(source, range) => {
                    self.state = LazyState::Opening(source.open(range));
                }
                LazyState::Opening(mut future) => match future.as_mut().poll(cx) {
                    Poll::Pending => {
                        self.state = LazyState::Opening(future);
                        return Poll::Pending;
                    }
                    Poll::Ready(Ok(stream)) => self.state = LazyState::Streaming(stream),
                    Poll::Ready(Err(error)) => return self.fail(error),
                },
                LazyState::Streaming(mut stream) => match stream.as_mut().poll_next(cx) {
                    Poll::Pending => {
                        self.state = LazyState::Streaming(stream);
                        return Poll::Pending;
                    }
                    Poll::Ready(Some(Ok(chunk))) => {
                        self.state = LazyState::Streaming(stream);
                        return Poll::Ready(Some(Ok(chunk)));
                    }
                    Poll::Ready(Some(Err(error))) => return self.fail(error),
                    Poll::Ready(None) => return Poll::Ready(None),
                },
                LazyState::Done => return Poll::Ready(None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges() {
        let r = |start, end| RangeOutcome::Satisfiable(ByteRange { start, end });
        assert_eq!(parse_range("bytes=0-9", 100), r(0, 9));
        assert_eq!(parse_range("bytes=90-", 100), r(90, 99));
        assert_eq!(parse_range("bytes=-10", 100), r(90, 99));
        assert_eq!(parse_range("bytes=-500", 100), r(0, 99));
        assert_eq!(parse_range("bytes=95-500", 100), r(95, 99));
        assert_eq!(parse_range("bytes=100-", 100), RangeOutcome::Unsatisfiable);
        assert_eq!(parse_range("bytes=-0", 100), RangeOutcome::Unsatisfiable);
        assert_eq!(parse_range("bytes=0-1,5-6", 100), RangeOutcome::Ignore);
        assert_eq!(parse_range("bytes=9-1", 100), RangeOutcome::Ignore);
        assert_eq!(parse_range("items=0-1", 100), RangeOutcome::Ignore);
    }

    #[test]
    fn builds_safe_dispositions() {
        assert_eq!(
            content_disposition(Disposition::Attachment, Some("báo cáo \"q1\".pdf")),
            "attachment; filename=\"b_o c_o _q1_.pdf\"; filename*=UTF-8''b%C3%A1o%20c%C3%A1o%20%22q1%22.pdf"
        );
        assert_eq!(content_disposition(Disposition::Inline, None), "inline");
    }
}
