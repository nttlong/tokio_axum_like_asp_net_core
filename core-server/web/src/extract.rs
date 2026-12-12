//! Extractors used by generated adapters. They wrap Axum's `Json`, `Query` and `Path` and
//! turn every rejection into a Problem Details [`AppError`] instead of Axum's plain-text bodies.
//!
//! | Failure | Status | Problem type |
//! |---|---|---|
//! | Missing / non-JSON `Content-Type` | 415 | `unsupported-media-type` |
//! | Body is not valid JSON | 400 | `malformed-json` |
//! | Valid JSON, wrong shape for the DTO | 422 | `incompatible-json` |
//! | Body larger than the configured limit | 413 | `payload-too-large` |
//! | Query string does not deserialize | 400 | `invalid-query` |
//! | Path parameter does not parse | 400 | `invalid-path-parameter` |

use crate::error::AppError;
use crate::problem::types;
use axum::Json;
use axum::extract::path::ErrorKind;
use axum::Form;
use axum::extract::rejection::{FormRejection, JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use http::StatusCode;
use http::request::Parts;
use serde::de::DeserializeOwned;
use std::marker::PhantomData;

/// JSON request body (`Content-Type: application/json` required).
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonBody<T>(pub T);

/// Form body (`Content-Type: application/x-www-form-urlencoded` required).
#[derive(Debug, Clone, Copy, Default)]
pub struct FormBody<T>(pub T);

impl<T, S> FromRequest<S> for FormBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Form::<T>::from_request(req, state).await {
            Ok(Form(value)) => Ok(Self(value)),
            Err(rejection) => Err(form_rejection(&rejection)),
        }
    }
}

pub fn form_rejection(rejection: &FormRejection) -> AppError {
    match rejection {
        FormRejection::InvalidFormContentType(_) => AppError::of_type(
            &types::UNSUPPORTED_MEDIA_TYPE,
            "Expected `Content-Type: application/x-www-form-urlencoded`.",
        ),
        FormRejection::FailedToDeserializeForm(e) => AppError::of_type(
            &types::INVALID_QUERY,
            format!("The query string is invalid: {}.", root_message(e)),
        ),
        FormRejection::FailedToDeserializeFormBody(e) => AppError::of_type(
            &types::INVALID_REQUEST_BODY,
            format!("The form body is invalid: {}.", root_message(e)),
        ),
        other => AppError::from_status(other.status()),
    }
}

/// Query-string input.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueryParams<T>(pub T);

/// Path parameters: a single value, or a tuple in the order they appear in the path.
#[derive(Debug, Clone, Copy, Default)]
pub struct PathParams<T>(pub T);

impl<T, S> FromRequest<S> for JsonBody<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(json_rejection(rejection)),
        }
    }
}

impl<T, S> FromRequestParts<S> for QueryParams<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match Query::<T>::from_request_parts(parts, state).await {
            Ok(Query(value)) => Ok(Self(value)),
            Err(rejection) => Err(query_rejection(&rejection)),
        }
    }
}

impl<T, S> FromRequestParts<S> for PathParams<T>
where
    T: DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match Path::<T>::from_request_parts(parts, state).await {
            Ok(Path(value)) => Ok(Self(value)),
            Err(rejection) => Err(path_rejection(rejection, &[])),
        }
    }
}

/// Parameter names of a path template, in order. Implemented by code `#[route]` generates.
pub trait PathNames {
    /// Names as they appear in the path, e.g. `["org", "id"]`.
    const NAMES: &'static [&'static str];
}

/// [`PathParams`] that knows the parameter names, so errors can name the offending parameter
/// even for a single value or a tuple. Used by generated adapters.
#[derive(Debug, Clone, Copy)]
pub struct NamedPathParams<T, N>(pub T, pub PhantomData<N>);

impl<T, N, S> FromRequestParts<S> for NamedPathParams<T, N>
where
    T: DeserializeOwned + Send,
    N: PathNames,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match Path::<T>::from_request_parts(parts, state).await {
            Ok(Path(value)) => Ok(Self(value, PhantomData)),
            Err(rejection) => Err(path_rejection(rejection, N::NAMES)),
        }
    }
}

/// The innermost message of an error chain (serde's message, without Axum's prefix).
fn root_message(error: &(dyn std::error::Error + 'static)) -> String {
    let mut current = error;
    while let Some(next) = current.source() {
        current = next;
    }
    current.to_string()
}

/// Maps a [`JsonRejection`] to a Problem Details error.
pub fn json_rejection(rejection: JsonRejection) -> AppError {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => AppError::of_type(
            &types::UNSUPPORTED_MEDIA_TYPE,
            "Expected a request with `Content-Type: application/json`.",
        ),
        JsonRejection::JsonSyntaxError(e) => AppError::of_type(
            &types::MALFORMED_JSON,
            format!("The request body is not valid JSON: {}.", root_message(&e)),
        ),
        JsonRejection::JsonDataError(e) => AppError::of_type(
            &types::INCOMPATIBLE_JSON,
            format!(
                "The JSON body does not match the expected shape: {}.",
                data_error_message(&e)
            ),
        ),
        JsonRejection::BytesRejection(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            AppError::new(
                crate::ProblemDetails::from_status(StatusCode::PAYLOAD_TOO_LARGE)
                    .with_detail("The request body exceeds the configured size limit."),
            )
        }
        JsonRejection::BytesRejection(_) => AppError::of_type(
            &types::INVALID_REQUEST_BODY,
            "The request body could not be read.",
        ),
        other => AppError::from_status(other.status()),
    }
}

/// `serde_path_to_error` formats as `path: message`; keep both, they only echo client input.
fn data_error_message(error: &(dyn std::error::Error + 'static)) -> String {
    match error.source() {
        Some(inner) => inner.to_string(),
        None => error.to_string(),
    }
}

/// Maps a [`QueryRejection`] to a Problem Details error.
pub fn query_rejection(rejection: &QueryRejection) -> AppError {
    match rejection {
        QueryRejection::FailedToDeserializeQueryString(e) => AppError::of_type(
            &types::INVALID_QUERY,
            format!("The query string is invalid: {}.", root_message(e)),
        ),
        other => AppError::from_status(other.status()),
    }
}

/// Maps a [`PathRejection`] to a Problem Details error. Messages name the parameter (when
/// `names` or the error knows it) but never the Rust type it was parsed into.
pub fn path_rejection(rejection: PathRejection, names: &[&str]) -> AppError {
    let named = |name: &str| format!("Path parameter `{name}` has an invalid value.");
    match rejection {
        PathRejection::FailedToDeserializePathParams(e) => {
            let detail = match e.kind() {
                ErrorKind::ParseErrorAtKey { key, .. }
                | ErrorKind::DeserializeError { key, .. }
                | ErrorKind::InvalidUtf8InPathParam { key } => named(key),
                ErrorKind::ParseErrorAtIndex { index, .. } => match names.get(*index) {
                    Some(name) => named(name),
                    None => format!("Path parameter #{} has an invalid value.", index + 1),
                },
                ErrorKind::ParseError { .. } => match names {
                    [name] => named(name),
                    _ => "A path parameter has an invalid value.".to_owned(),
                },
                _ => return AppError::internal(e),
            };
            AppError::of_type(&types::INVALID_PATH_PARAMETER, detail)
        }
        other => AppError::internal(other),
    }
}
