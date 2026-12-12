//! Success responses. Handlers return plain DTOs (`200 OK`, `application/json`), [`Created`]
//! (`201`), [`NoContent`] / `()` (`204`, no body), or `Result<_, AppError>` of these.
//! No success envelope is added: the DTO is the JSON body.

use crate::error::AppError;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;

/// Converts a handler's success value into an HTTP response.
pub trait IntoApiResponse {
    /// Builds the response.
    fn into_api_response(self) -> Response;
}

impl<T: Serialize> IntoApiResponse for T {
    fn into_api_response(self) -> Response {
        json_response(StatusCode::OK, &self)
    }
}

/// `201 Created` with the value as JSON body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created<T>(pub T);

impl<T: Serialize> IntoApiResponse for Created<T> {
    fn into_api_response(self) -> Response {
        json_response(StatusCode::CREATED, &self.0)
    }
}

impl<T: Serialize> IntoResponse for Created<T> {
    fn into_response(self) -> Response {
        self.into_api_response()
    }
}

/// `204 No Content`, without body or `Content-Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoContent;

impl IntoApiResponse for NoContent {
    fn into_api_response(self) -> Response {
        StatusCode::NO_CONTENT.into_response()
    }
}

impl IntoResponse for NoContent {
    fn into_response(self) -> Response {
        self.into_api_response()
    }
}

fn json_response<T: Serialize + ?Sized>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(body) => {
            let mut response = (status, body).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        }
        Err(error) => AppError::internal(error).into_response(),
    }
}
