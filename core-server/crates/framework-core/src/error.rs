//! Centralized application error type. Every [`AppError`] becomes an RFC 9457 Problem Details
//! response; internal causes are logged and never sent to the client.

use crate::problem::{ProblemDetails, ProblemType, types};
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Generic, client-safe detail for unexpected server errors.
pub const INTERNAL_ERROR_DETAIL: &str =
    "An unexpected error occurred while processing the request.";

/// An error a handler can return (`Result<T, AppError>`). Converts into a Problem Details
/// response with `Content-Type: application/problem+json`.
///
/// Any `std::error::Error` converts into an `AppError` with `?`: it becomes a generic
/// `500 Internal Server Error`, and the original error is logged but not exposed.
pub struct AppError {
    problem: ProblemDetails,
    headers: HeaderMap,
    source: Option<BoxError>,
}

impl AppError {
    /// Wraps an arbitrary Problem Details object.
    pub fn new(problem: ProblemDetails) -> Self {
        Self {
            problem,
            headers: HeaderMap::new(),
            source: None,
        }
    }

    /// An `about:blank` problem for `status`.
    pub fn from_status(status: StatusCode) -> Self {
        Self::new(ProblemDetails::from_status(status))
    }

    /// A problem of a documented framework type, with a client-safe `detail`.
    pub fn of_type(problem_type: &ProblemType, detail: impl Into<String>) -> Self {
        Self::new(ProblemDetails::from_type(problem_type).with_detail(detail))
    }

    /// `400` validation failure with the `errors` extension.
    pub fn validation(errors: ValidationErrors) -> Self {
        let base = ProblemDetails::from_type(&types::VALIDATION_ERROR)
            .with_detail("One or more input fields are invalid.");
        match base.clone().with_extension("errors", &errors.0) {
            Ok(problem) => Self::new(problem),
            Err(_) => Self::new(base),
        }
    }

    /// `400 Bad Request` (`about:blank`) with a client-safe detail.
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::new(ProblemDetails::from_status(StatusCode::BAD_REQUEST).with_detail(detail))
    }

    /// `401` with a `WWW-Authenticate` challenge such as `Bearer`.
    pub fn unauthorized(challenge: &'static str, detail: impl Into<String>) -> Self {
        Self::of_type(&types::AUTHENTICATION_REQUIRED, detail).with_header(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(challenge),
        )
    }

    /// `403 Access denied`.
    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::of_type(&types::ACCESS_DENIED, detail)
    }

    /// `404 Resource not found`.
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::of_type(&types::RESOURCE_NOT_FOUND, detail)
    }

    /// `409 Conflict`.
    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::of_type(&types::CONFLICT, detail)
    }

    /// `500 Internal Server Error` with a generic detail. `source` is logged, never sent.
    pub fn internal(source: impl Into<BoxError>) -> Self {
        let mut error = Self::new(
            ProblemDetails::from_status(StatusCode::INTERNAL_SERVER_ERROR)
                .with_detail(INTERNAL_ERROR_DETAIL),
        );
        error.source = Some(source.into());
        error
    }

    /// Adds a response header, e.g. `Allow` or `WWW-Authenticate`.
    #[must_use]
    pub fn with_header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.append(name, value);
        self
    }

    /// Sets the problem's `instance` URI reference.
    #[must_use]
    pub fn with_instance(mut self, instance: impl Into<String>) -> Self {
        self.problem = self.problem.with_instance(instance);
        self
    }

    /// The Problem Details that will be sent.
    pub fn problem(&self) -> &ProblemDetails {
        &self.problem
    }

    /// The HTTP status that will be sent.
    pub fn status(&self) -> StatusCode {
        self.problem.status()
    }
}

impl<E> From<E> for AppError
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(error: E) -> Self {
        Self::internal(error)
    }
}

impl fmt::Debug for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppError")
            .field("problem", &self.problem)
            .field("source", &self.source.as_ref().map(|s| s.to_string()))
            .finish()
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.problem.title(), self.problem.status())?;
        if let Some(detail) = self.problem.detail() {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let Some(source) = &self.source {
            tracing::error!(error = %source, status = %self.problem.status(), "request failed");
        }
        let mut response = self.problem.into_response();
        let headers = response.headers_mut();
        for (name, value) in &self.headers {
            headers.append(name.clone(), value.clone());
        }
        response
    }
}

/// Field-level validation messages, sent as the `errors` extension of a 400 problem.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationErrors(BTreeMap<String, Vec<String>>);

impl ValidationErrors {
    /// No errors yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a message for `field`.
    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) -> &mut Self {
        self.0.entry(field.into()).or_default().push(message.into());
        self
    }

    /// `true` if nothing was recorded.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `Ok(())` if empty, otherwise the matching [`AppError::validation`].
    pub fn into_result(self) -> Result<(), AppError> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(AppError::validation(self))
        }
    }

    /// Messages per field.
    pub fn fields(&self) -> &BTreeMap<String, Vec<String>> {
        &self.0
    }
}
