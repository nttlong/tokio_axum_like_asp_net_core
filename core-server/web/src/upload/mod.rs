mod multipart;

use crate::context::{RequestContext, is_length_limit};
use crate::error::AppError;
use crate::problem::{ProblemDetails, types};
use axum::extract::FromRequestParts;
use bytes::Bytes;
use futures_util::Stream;
use http::header;
use http::request::Parts;
use multipart::{MultipartError, MultipartReader, PartHeaders};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use unvs_commons::BoxFuture;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadGroup {
    pub name: &'static str,
    pub min_count: u32,
    pub max_count: u32,
    pub max_size: Option<u64>,
    pub extensions: &'static [&'static str],
    pub media_types: &'static [&'static str],
}

impl UploadGroup {
    pub fn accepts_extension(&self, extension: Option<&str>) -> bool {
        self.extensions.is_empty()
            || extension.is_some_and(|e| self.extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
    }

    pub fn accepts_media_type(&self, media_type: &str) -> bool {
        if self.media_types.is_empty() {
            return true;
        }
        let essence = media_essence(media_type);
        self.media_types
            .iter()
            .any(|allowed| match allowed.strip_suffix("/*") {
                Some(family) => essence
                    .split_once('/')
                    .is_some_and(|(kind, _)| kind.eq_ignore_ascii_case(family)),
                None => essence.eq_ignore_ascii_case(allowed),
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadRules {
    pub data_field: &'static str,
    pub groups: &'static [UploadGroup],
}

impl UploadRules {
    pub fn group(&self, name: &str) -> Option<&'static UploadGroup> {
        self.groups.iter().find(|g| g.name == name)
    }
}

pub trait UploadSpec: 'static {
    const RULES: UploadRules;
}

#[derive(Debug, Clone)]
pub struct UploadSettings {
    pub temp_dir: PathBuf,
    pub max_request_size: u64,
    pub max_file_size: u64,
    pub max_files: usize,
    pub max_json_size: usize,
    pub max_header_size: usize,
    pub timeout: Duration,
    pub temp_quota: u64,
    pub max_in_memory: u64,
}

impl Default for UploadSettings {
    fn default() -> Self {
        Self {
            temp_dir: std::env::temp_dir().join("framework-uploads"),
            max_request_size: 100 * MIB,
            max_file_size: 25 * MIB,
            max_files: 32,
            max_json_size: MIB as usize,
            max_header_size: 16 * 1024,
            timeout: Duration::from_secs(300),
            temp_quota: 2 * 1024 * MIB,
            max_in_memory: 16 * MIB,
        }
    }
}

const MIB: u64 = 1024 * 1024;

pub trait UploadScanner: Send + Sync {
    fn scan<'a>(&'a self, file: &'a UploadFile) -> BoxFuture<'a, Result<(), AppError>>;
}

pub(crate) struct UploadRuntime {
    pub(crate) settings: UploadSettings,
    in_use: AtomicU64,
    live_files: AtomicU64,
    scanner: Option<Arc<dyn UploadScanner>>,
}

impl fmt::Debug for UploadRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadRuntime")
            .field("settings", &self.settings)
            .field("in_use", &self.in_use.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl UploadRuntime {
    pub(crate) fn new(settings: UploadSettings, scanner: Option<Arc<dyn UploadScanner>>) -> Self {
        Self {
            settings,
            in_use: AtomicU64::new(0),
            live_files: AtomicU64::new(0),
            scanner,
        }
    }

    fn reserve(&self, bytes: u64) -> bool {
        self.in_use
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= self.settings.temp_quota)
            })
            .is_ok()
    }

    fn release(&self, bytes: u64) {
        self.in_use.fetch_sub(bytes, Ordering::AcqRel);
    }

    pub(crate) fn stats(&self) -> UploadStats {
        UploadStats {
            temp_bytes: self.in_use.load(Ordering::Acquire),
            temp_files: self.live_files.load(Ordering::Acquire),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UploadStats {
    pub temp_bytes: u64,
    pub temp_files: u64,
}

struct TempGuard {
    path: PathBuf,
    reserved: AtomicU64,
    persisted: AtomicBool,
    runtime: Arc<UploadRuntime>,
}

impl TempGuard {
    fn create(runtime: &Arc<UploadRuntime>) -> Self {
        static SEED: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let random = SEED.get_or_init(RandomState::new).hash_one((
            n,
            std::process::id(),
            std::time::SystemTime::now(),
        ));
        let path = runtime
            .settings
            .temp_dir
            .join(format!("upload-{random:016x}-{n}.part"));
        runtime.live_files.fetch_add(1, Ordering::AcqRel);
        Self {
            path,
            reserved: AtomicU64::new(0),
            persisted: AtomicBool::new(false),
            runtime: Arc::clone(runtime),
        }
    }

    fn reserve(&self, bytes: u64) -> bool {
        if self.runtime.reserve(bytes) {
            self.reserved.fetch_add(bytes, Ordering::AcqRel);
            true
        } else {
            false
        }
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        self.runtime.release(*self.reserved.get_mut());
        let runtime = Arc::clone(&self.runtime);
        if *self.persisted.get_mut() {
            runtime.live_files.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        let path = std::mem::take(&mut self.path);
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    for attempt in 0..40 {
                        match tokio::fs::remove_file(&path).await {
                            Ok(()) => break,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                            Err(error) if attempt == 39 => {
                                tracing::warn!(error = %error, "temporary upload file could not be removed");
                            }
                            Err(_) => tokio::time::sleep(Duration::from_millis(25)).await,
                        }
                    }
                    runtime.live_files.fetch_sub(1, Ordering::AcqRel);
                });
            }
            Err(_) => {
                if let Err(error) = std::fs::remove_file(&path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(error = %error, "temporary upload file could not be removed");
                }
                runtime.live_files.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}

#[derive(Clone)]
pub struct UploadFile {
    field: Arc<str>,
    original_name: Option<Arc<str>>,
    file_name: Option<Arc<str>>,
    content_type: Arc<str>,
    extension: Option<Arc<str>>,
    size: u64,
    guard: Arc<TempGuard>,
}

impl fmt::Debug for UploadFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadFile")
            .field("field", &self.field)
            .field("file_name", &self.file_name)
            .field("content_type", &self.content_type)
            .field("size", &self.size)
            .finish()
    }
}

impl UploadFile {
    pub fn field_name(&self) -> &str {
        &self.field
    }

    pub fn original_file_name(&self) -> Option<&str> {
        self.original_name.as_deref()
    }

    pub fn file_name(&self) -> Option<&str> {
        self.file_name.as_deref()
    }

    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    pub fn extension(&self) -> Option<&str> {
        self.extension.as_deref()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn temp_path(&self) -> &Path {
        &self.guard.path
    }

    pub async fn bytes(&self) -> Result<Bytes, AppError> {
        self.bytes_limited(self.guard.runtime.settings.max_in_memory)
            .await
    }

    pub async fn bytes_limited(&self, limit: u64) -> Result<Bytes, AppError> {
        if self.size > limit {
            return Err(AppError::of_type(
                &types::FILE_TOO_LARGE,
                format!(
                    "The uploaded file is {} bytes; reading it into memory is limited to {limit} bytes. Stream it with `open_stream` instead.",
                    self.size
                ),
            ));
        }
        let data = tokio::fs::read(&self.guard.path).await?;
        Ok(Bytes::from(data))
    }

    pub async fn read_prefix(&self, length: usize) -> Result<Bytes, AppError> {
        use tokio::io::AsyncReadExt;
        let file = tokio::fs::File::open(&self.guard.path).await?;
        let mut buffer = Vec::with_capacity(length.min(64 * 1024));
        file.take(length as u64).read_to_end(&mut buffer).await?;
        Ok(Bytes::from(buffer))
    }

    pub async fn open_stream(&self) -> Result<UploadFileStream, AppError> {
        let file = tokio::fs::File::open(&self.guard.path).await?;
        Ok(UploadFileStream {
            inner: ReaderStream::with_capacity(file, 64 * 1024),
            _guard: Arc::clone(&self.guard),
        })
    }

    pub async fn save_to(&self, directory: &Path, file_name: &str) -> Result<PathBuf, AppError> {
        let target = safe_target(directory, file_name)?;
        let mut source = tokio::fs::File::open(&self.guard.path).await?;
        let mut destination = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::AlreadyExists => {
                    AppError::conflict(format!("A file named `{file_name}` already exists."))
                }
                _ => AppError::internal(error),
            })?;
        tokio::io::copy(&mut source, &mut destination).await?;
        destination.flush().await?;
        Ok(target)
    }

    pub async fn persist(self, directory: &Path, file_name: &str) -> Result<PathBuf, AppError> {
        let target = safe_target(directory, file_name)?;
        if tokio::fs::try_exists(&target).await? {
            return Err(AppError::conflict(format!(
                "A file named `{file_name}` already exists."
            )));
        }
        match tokio::fs::rename(&self.guard.path, &target).await {
            Ok(()) => {
                self.guard.persisted.store(true, Ordering::Release);
                Ok(target)
            }
            Err(_) => self.save_to(directory, file_name).await,
        }
    }
}

fn safe_target(directory: &Path, file_name: &str) -> Result<PathBuf, AppError> {
    let valid = !file_name.is_empty()
        && file_name.len() <= 255
        && file_name != "."
        && file_name != ".."
        && !file_name.starts_with('.')
        && file_name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
        && !file_name.contains("..")
        && sanitize_file_name(file_name).as_deref() == Some(file_name);
    if !valid {
        return Err(AppError::internal(std::io::Error::other(
            "refusing to save an upload under an unsafe file name; choose a server-side name of letters, digits, `.`, `_`, `-`",
        )));
    }
    Ok(directory.join(file_name))
}

pub struct UploadFileStream {
    inner: ReaderStream<tokio::fs::File>,
    _guard: Arc<TempGuard>,
}

impl fmt::Debug for UploadFileStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadFileStream").finish_non_exhaustive()
    }
}

impl Stream for UploadFileStream {
    type Item = std::io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

#[derive(Debug, Clone, Default)]
pub struct UploadFileCollection {
    groups: Vec<(&'static str, Vec<UploadFile>)>,
}

impl UploadFileCollection {
    fn for_rules(rules: &UploadRules) -> Self {
        Self {
            groups: rules.groups.iter().map(|g| (g.name, Vec::new())).collect(),
        }
    }

    fn push(&mut self, group: &'static str, file: UploadFile) {
        if let Some((_, files)) = self.groups.iter_mut().find(|(name, _)| *name == group) {
            files.push(file);
        }
    }

    pub fn get(&self, key: &str) -> Option<&UploadFile> {
        self.get_all(key).first()
    }

    pub fn get_all(&self, key: &str) -> &[UploadFile] {
        self.groups
            .iter()
            .find(|(name, _)| *name == key)
            .map_or(&[], |(_, files)| files.as_slice())
    }

    pub fn require(&self, key: &str) -> Result<&UploadFile, AppError> {
        self.get(key).ok_or_else(|| {
            let mut errors = BTreeMap::new();
            errors.insert(
                key.to_owned(),
                vec![format!("A file is required in `{key}`.")],
            );
            upload_error(
                &types::UPLOAD_REJECTED,
                "A required file is missing.",
                errors,
            )
        })
    }

    pub fn contains(&self, key: &str) -> bool {
        !self.get_all(key).is_empty()
    }

    pub fn count(&self, key: &str) -> usize {
        self.get_all(key).len()
    }

    pub fn total_count(&self) -> usize {
        self.groups.iter().map(|(_, files)| files.len()).sum()
    }

    pub fn total_size(&self) -> u64 {
        self.iter().map(UploadFile::size).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.total_count() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &UploadFile> {
        self.groups.iter().flat_map(|(_, files)| files.iter())
    }

    pub fn groups(&self) -> impl Iterator<Item = (&'static str, &[UploadFile])> {
        self.groups
            .iter()
            .map(|(name, files)| (*name, files.as_slice()))
    }
}

#[derive(Debug, Clone)]
pub struct UploadRequest<TData = ()> {
    pub data: TData,
    pub files: UploadFileCollection,
}

pub struct UploadInput<T, S>(pub UploadRequest<T>, pub PhantomData<S>);

impl<T, S> fmt::Debug for UploadInput<T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadInput").finish_non_exhaustive()
    }
}

impl<T, S, St> FromRequestParts<St> for UploadInput<T, S>
where
    T: DeserializeOwned + Send + 'static,
    S: UploadSpec,
    St: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &St) -> Result<Self, Self::Rejection> {
        let context = parts
            .extensions
            .get::<RequestContext>()
            .cloned()
            .ok_or_else(|| AppError::internal(std::io::Error::other("upload outside a request")))?;
        let runtime = parts
            .extensions
            .get::<Arc<UploadRuntime>>()
            .cloned()
            .ok_or_else(|| {
                AppError::internal(std::io::Error::other(
                    "upload endpoint reached without upload settings",
                ))
            })?;
        let content_type = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let Some(boundary) = multipart::boundary(content_type) else {
            let is_form = content_type
                .split(';')
                .next()
                .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("multipart/form-data"));
            return Err(if is_form {
                AppError::of_type(
                    &types::MALFORMED_MULTIPART,
                    "The `multipart/form-data` content type has no valid `boundary` parameter.",
                )
            } else {
                AppError::of_type(
                    &types::UNSUPPORTED_MEDIA_TYPE,
                    "Expected a request with `Content-Type: multipart/form-data` and a boundary.",
                )
            });
        };
        let body = context.take_body_stream()?.into_body();
        let reader = MultipartReader::new(body, &boundary, runtime.settings.max_header_size);
        let timeout = runtime.settings.timeout;
        let parsed = tokio::time::timeout(
            timeout,
            read_upload::<T>(reader, &S::RULES, &runtime, context.path()),
        )
        .await;
        match parsed {
            Ok(result) => result.map(|request| Self(request, PhantomData)),
            Err(_) => Err(AppError::new(
                ProblemDetails::from_type(&types::UPLOAD_TIMEOUT)
                    .with_detail("The upload was not received within the configured time limit."),
            )),
        }
    }
}

fn upload_error(
    problem: &crate::problem::ProblemType,
    detail: &str,
    errors: BTreeMap<String, Vec<String>>,
) -> AppError {
    let base = ProblemDetails::from_type(problem).with_detail(detail);
    match base.clone().with_extension("errors", &errors) {
        Ok(problem) => AppError::new(problem),
        Err(_) => AppError::new(base),
    }
}

fn single_error(
    problem: &crate::problem::ProblemType,
    detail: &str,
    field: &str,
    message: String,
) -> AppError {
    let mut errors = BTreeMap::new();
    errors.insert(field.to_owned(), vec![message]);
    upload_error(problem, detail, errors)
}

fn multipart_error(error: MultipartError, instance: &str) -> AppError {
    match error {
        MultipartError::Malformed(reason) => AppError::of_type(
            &types::MALFORMED_MULTIPART,
            format!("The multipart body is malformed: {reason}."),
        ),
        MultipartError::HeadersTooLarge => AppError::of_type(
            &types::FILE_TOO_LARGE,
            "The headers of a multipart part exceed the configured limit.",
        ),
        MultipartError::Body(error) if is_length_limit(&error) => {
            AppError::new(crate::context::content_too_large(instance))
        }
        MultipartError::Body(_) => AppError::of_type(
            &types::INVALID_REQUEST_BODY,
            "The request body could not be read.",
        ),
    }
}

pub fn sanitize_file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = last
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '"' | '\\' | '/' | ':' | '*' | '?' | '<' | '>' | '|')
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return None;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed).trim_end();
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (stem.len() == 4
        && stem.is_ascii()
        && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
        && stem.as_bytes()[3].is_ascii_digit());
    let mut out = String::new();
    if reserved {
        out.push('_');
    }
    for c in trimmed.chars() {
        if out.len() + c.len_utf8() > 255 {
            break;
        }
        out.push(c);
    }
    Some(out)
}

fn extension_of(name: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() || extension.is_empty() {
        return None;
    }
    extension
        .bytes()
        .all(|b| b.is_ascii_alphanumeric())
        .then(|| extension.to_ascii_lowercase())
}

fn media_essence(value: &str) -> &str {
    value.split(';').next().unwrap_or(value).trim()
}

async fn read_upload<T: DeserializeOwned>(
    mut reader: MultipartReader,
    rules: &UploadRules,
    runtime: &Arc<UploadRuntime>,
    instance: &str,
) -> Result<UploadRequest<T>, AppError> {
    let settings = &runtime.settings;
    let mut files = UploadFileCollection::for_rules(rules);
    let mut data: Option<T> = None;
    let mut total_files = 0usize;
    while let Some(part) = reader
        .next_part()
        .await
        .map_err(|e| multipart_error(e, instance))?
    {
        let Some(name) = part.name.clone() else {
            return Err(AppError::of_type(
                &types::MALFORMED_MULTIPART,
                "A multipart part has no field name.",
            ));
        };
        if name == rules.data_field {
            if data.is_some() {
                return Err(AppError::of_type(
                    &types::MALFORMED_MULTIPART,
                    format!("The JSON part `{name}` appears more than once."),
                ));
            }
            if part.file_name.is_some() {
                return Err(single_error(
                    &types::UPLOAD_REJECTED,
                    "The upload was rejected.",
                    &name,
                    format!("`{name}` must be a JSON text part, not a file."),
                ));
            }
            data = Some(read_json(&mut reader, settings.max_json_size, &name, instance).await?);
            continue;
        }
        let Some(group) = rules.group(&name) else {
            return Err(single_error(
                &types::UPLOAD_REJECTED,
                "The upload contains an undeclared part.",
                &name,
                format!("`{name}` is not an accepted upload field."),
            ));
        };
        if part.file_name.is_none() {
            return Err(single_error(
                &types::UPLOAD_REJECTED,
                "The upload was rejected.",
                &name,
                format!("`{name}` must be a file part with a file name."),
            ));
        }
        total_files += 1;
        if total_files > settings.max_files {
            return Err(single_error(
                &types::FILE_TOO_LARGE,
                "The upload contains too many files.",
                &name,
                format!(
                    "At most {} files are accepted per request.",
                    settings.max_files
                ),
            ));
        }
        if files.count(group.name) >= group.max_count as usize {
            return Err(single_error(
                &types::UPLOAD_REJECTED,
                "The upload was rejected.",
                &name,
                format!(
                    "At most {} file(s) are accepted in `{name}`.",
                    group.max_count
                ),
            ));
        }
        let file = write_part(&mut reader, part, group, runtime, instance).await?;
        if let Some(scanner) = &runtime.scanner {
            scanner.scan(&file).await?;
        }
        files.push(group.name, file);
    }
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for group in rules.groups {
        let count = files.count(group.name) as u32;
        if count < group.min_count {
            let message = if group.min_count == 1 {
                format!("A file is required in `{}`.", group.name)
            } else {
                format!(
                    "At least {} files are required in `{}`.",
                    group.min_count, group.name
                )
            };
            errors
                .entry(group.name.to_owned())
                .or_default()
                .push(message);
        }
    }
    let data = match data {
        Some(data) => data,
        None => match serde_json::from_value::<T>(serde_json::Value::Null) {
            Ok(data) => data,
            Err(_) => {
                errors
                    .entry(rules.data_field.to_owned())
                    .or_default()
                    .push(format!("The JSON part `{}` is required.", rules.data_field));
                return Err(upload_error(
                    &types::UPLOAD_REJECTED,
                    "The upload was rejected.",
                    errors,
                ));
            }
        },
    };
    if !errors.is_empty() {
        return Err(upload_error(
            &types::UPLOAD_REJECTED,
            "The upload was rejected.",
            errors,
        ));
    }
    Ok(UploadRequest { data, files })
}

async fn read_json<T: DeserializeOwned>(
    reader: &mut MultipartReader,
    limit: usize,
    name: &str,
    instance: &str,
) -> Result<T, AppError> {
    let mut buffer: Vec<u8> = Vec::new();
    while let Some(chunk) = reader
        .read_chunk()
        .await
        .map_err(|e| multipart_error(e, instance))?
    {
        if buffer.len() + chunk.len() > limit {
            return Err(single_error(
                &types::FILE_TOO_LARGE,
                "The JSON data part exceeds the configured limit.",
                name,
                format!("`{name}` is limited to {limit} bytes."),
            ));
        }
        buffer.extend_from_slice(&chunk);
    }
    let mut deserializer = serde_json::Deserializer::from_slice(&buffer);
    match T::deserialize(&mut deserializer).and_then(|value| deserializer.end().map(|()| value)) {
        Ok(value) => Ok(value),
        Err(error) if error.is_data() => Err(single_error(
            &types::INCOMPATIBLE_JSON,
            "The JSON data part does not match the expected shape.",
            name,
            error.to_string(),
        )),
        Err(error) => Err(single_error(
            &types::MALFORMED_JSON,
            "The JSON data part is not valid JSON.",
            name,
            error.to_string(),
        )),
    }
}

async fn write_part(
    reader: &mut MultipartReader,
    part: PartHeaders,
    group: &'static UploadGroup,
    runtime: &Arc<UploadRuntime>,
    instance: &str,
) -> Result<UploadFile, AppError> {
    let original = part.file_name.unwrap_or_default();
    let file_name = sanitize_file_name(&original);
    let extension = file_name.as_deref().and_then(extension_of);
    let content_type = part
        .content_type
        .as_deref()
        .map(media_essence)
        .filter(|v| !v.is_empty())
        .unwrap_or("application/octet-stream")
        .to_ascii_lowercase();
    if !group.accepts_extension(extension.as_deref()) {
        return Err(single_error(
            &types::UNSUPPORTED_FILE_TYPE,
            "A file has a type this upload does not accept.",
            group.name,
            format!(
                "Accepted extensions for `{}`: {}.",
                group.name,
                group.extensions.join(", ")
            ),
        ));
    }
    if !group.accepts_media_type(&content_type) {
        return Err(single_error(
            &types::UNSUPPORTED_FILE_TYPE,
            "A file has a type this upload does not accept.",
            group.name,
            format!(
                "Accepted media types for `{}`: {}.",
                group.name,
                group.media_types.join(", ")
            ),
        ));
    }
    let limit = group.max_size.unwrap_or(runtime.settings.max_file_size);
    let guard = TempGuard::create(runtime);
    let mut size: u64 = 0;
    {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&guard.path)
            .await?;
        while let Some(chunk) = reader
            .read_chunk()
            .await
            .map_err(|e| multipart_error(e, instance))?
        {
            size += chunk.len() as u64;
            if size > limit {
                return Err(single_error(
                    &types::FILE_TOO_LARGE,
                    "A file exceeds its size limit.",
                    group.name,
                    format!("Each file in `{}` is limited to {limit} bytes.", group.name),
                ));
            }
            if !guard.reserve(chunk.len() as u64) {
                return Err(AppError::of_type(
                    &types::UPLOAD_CAPACITY_EXHAUSTED,
                    "Temporary upload storage is full; retry later.",
                ));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
    }
    Ok(UploadFile {
        field: Arc::from(group.name),
        original_name: (!original.is_empty()).then(|| Arc::from(original.as_str())),
        file_name: file_name.map(Arc::from),
        content_type: Arc::from(content_type.as_str()),
        extension: extension.map(Arc::from),
        size,
        guard: Arc::new(guard),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_untrusted_names() {
        assert_eq!(
            sanitize_file_name("../../etc/passwd").as_deref(),
            Some("passwd")
        );
        assert_eq!(
            sanitize_file_name("C:\\Users\\a\\photo.PNG").as_deref(),
            Some("photo.PNG")
        );
        assert_eq!(sanitize_file_name("..").as_deref(), None);
        assert_eq!(
            sanitize_file_name("a\u{0}b\".txt").as_deref(),
            Some("ab.txt")
        );
        assert_eq!(extension_of("photo.PNG").as_deref(), Some("png"));
        assert_eq!(extension_of(".bashrc"), None);
    }

    #[test]
    fn matches_media_families() {
        let group = UploadGroup {
            name: "a",
            min_count: 0,
            max_count: 1,
            max_size: None,
            extensions: &[],
            media_types: &["image/*", "application/pdf"],
        };
        assert!(group.accepts_media_type("image/png"));
        assert!(group.accepts_media_type("application/pdf; charset=binary"));
        assert!(!group.accepts_media_type("text/plain"));
    }
}
