#![forbid(unsafe_code)]

pub mod auth;
pub mod config {
    pub use crate::tls::TlsSettings;
    pub use unvs_commons::config::*;
}
mod tls;
pub mod context;
pub mod error;
pub mod extract;
pub mod file;
pub mod openapi;
pub mod privilege;
pub mod problem;
pub mod response;
pub mod routing;
pub mod security;
pub mod server;
pub mod upload;

pub use unvs_commons::di;

pub use config::{Config, ConfigError, ConfigLoader, Secret};
pub use context::{
    BodyMode, CancellationToken, ContextError, ContextInitializer, Identity, RequestContext,
    RequestContextAccessor, RequestContextInner,
};
pub use di::{
    BoxError, Dependency, DiError, Factory, Graph, GraphBuilder, GraphStats, Injectable, bind,
    provide,
};
pub use error::{AppError, ValidationErrors};
pub use file::{ByteStream, FileResponse, FileSource, LocalFile, MemoryFile, StreamFile};
pub use privilege::{
    EndpointMetadata, GrantedPrivileges, Privilege, PrivilegeFlags, PrivilegeMatch,
    PrivilegeRequirement,
};
pub use openapi::{ApiKeyIn, ApiSchema, SwaggerLogin, SwaggerSettings};
pub use problem::{ProblemDetails, ProblemType};
pub use response::{Created, IntoApiResponse, NoContent};
pub use routing::{Controller, RouteHandler, RouteInfo, Routes};
pub use security::{
    AuthController, AuthError, AuthMiddleware, Claims, IntoIdentity, AuthenticatedIdentity, AuthenticationProvider, AuthorizationProvider,
    AuthorizationRequest, PolicyRequest, SecurityPolicy,
};
pub use server::{Application, BuildError, ContextServer, Group, Server, ServerError};
pub use unvs_macros::{
    api, auth_policy, authorize, controller, dto, injectable, privileges, public, route, routes, upload,
};
pub use upload::{
    UploadFile, UploadFileCollection, UploadRequest, UploadScanner, UploadSettings, UploadStats,
};

pub mod prelude {
    pub use crate::{
        AppError, AuthController, AuthMiddleware, AuthenticatedIdentity, Claims, IntoIdentity, AuthenticationProvider, AuthorizationProvider, BodyMode,
        Config, ContextInitializer, ContextServer, Controller, Created, Factory, FileResponse,
        Identity, Injectable, LocalFile, MemoryFile, NoContent, Privilege, PrivilegeFlags,
        ProblemDetails, RequestContext, RequestContextAccessor, Routes, Server, UploadFile,
        UploadFileCollection, UploadRequest, ValidationErrors, auth_policy, authorize, bind,
        api, controller, dto, injectable, privileges, provide, public, route, routes, upload,
    };
    pub use std::sync::Arc;
}

#[doc(hidden)]
pub mod __private {
    pub use serde_json;
    pub use crate::response::IntoApiResponse;
    pub use axum::response::Response;
    pub use axum::routing;
    pub use http::Method;
    pub use serde;

    use crate::{AppError, NoContent};
    use axum::response::IntoResponse;
    use http::{HeaderValue, StatusCode, header};

    pub fn respond_result<T: IntoApiResponse, E: IntoResponse>(result: Result<T, E>) -> Response {
        match result {
            Ok(value) => value.into_api_response(),
            Err(error) => error.into_response(),
        }
    }

    pub fn respond_unit_result<E: IntoResponse>(result: Result<(), E>) -> Response {
        match result {
            Ok(()) => NoContent.into_api_response(),
            Err(error) => error.into_response(),
        }
    }

    pub fn no_content() -> Response {
        NoContent.into_api_response()
    }

    pub fn raw<T: IntoResponse>(value: T, content_type: &'static str) -> Response {
        let mut response = value.into_response();
        if response.status().is_success() {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        }
        response
    }

    pub fn raw_result<T: IntoResponse, E: IntoResponse>(
        result: Result<T, E>,
        content_type: &'static str,
    ) -> Response {
        match result {
            Ok(value) => raw(value, content_type),
            Err(error) => error.into_response(),
        }
    }

    pub fn with_success_status(mut response: Response, status: u16) -> Response {
        if response.status().is_success() {
            match StatusCode::from_u16(status) {
                Ok(status) => *response.status_mut() = status,
                Err(error) => return AppError::internal(error).into_response(),
            }
        }
        response
    }
}
