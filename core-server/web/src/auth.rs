//! Minimal authentication/authorization middleware hook.
//!
//! [`AuthLayer`] runs a synchronous check on the request head and short-circuits with
//! `401` (plus `WWW-Authenticate`) or `403` Problem Details. Credential verification itself
//! (tokens, sessions, identity providers) is the application's job and out of scope here.

use crate::error::AppError;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use http::request::Parts;
use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tower::{Layer, Service};

/// Outcome of an authentication check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthDecision {
    Authenticated(crate::context::Identity),
    /// Let the request through.
    Allow,
    /// No or invalid credentials: `401` with a `WWW-Authenticate` challenge.
    Unauthenticated,
    /// Valid credentials without permission: `403`.
    Forbidden,
}

type Check = Arc<dyn Fn(&Parts) -> AuthDecision + Send + Sync>;

/// Tower layer that applies an authentication check. Use on a [`Route`](crate::Route) group or
/// the whole [`Server`](crate::Server).
#[derive(Clone)]
pub struct AuthLayer {
    check: Check,
    challenge: &'static str,
}

impl AuthLayer {
    /// `challenge` is the `WWW-Authenticate` value sent with 401s, e.g. `Bearer`.
    pub fn new(
        challenge: &'static str,
        check: impl Fn(&Parts) -> AuthDecision + Send + Sync + 'static,
    ) -> Self {
        Self {
            check: Arc::new(check),
            challenge,
        }
    }
}

impl fmt::Debug for AuthLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthLayer")
            .field("challenge", &self.challenge)
            .finish()
    }
}

impl<S> Layer<S> for AuthLayer {
    type Service = AuthService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        AuthService {
            inner,
            layer: self.clone(),
        }
    }
}

/// Service produced by [`AuthLayer`].
#[derive(Clone)]
pub struct AuthService<S> {
    inner: S,
    layer: AuthLayer,
}

impl<S> fmt::Debug for AuthService<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthService")
            .field("layer", &self.layer)
            .finish()
    }
}

impl<S> Service<Request> for AuthService<S>
where
    S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let (parts, body) = request.into_parts();
        let rejection = match (self.layer.check)(&parts) {
            AuthDecision::Allow => None,
            AuthDecision::Authenticated(identity) => {
                if let Some(context) =
                    crate::context::RequestContext::from_extensions(&parts.extensions)
                {
                    context.set_user(identity);
                }
                None
            }
            AuthDecision::Unauthenticated => Some(AppError::unauthorized(
                self.layer.challenge,
                "Valid credentials are required.",
            )),
            AuthDecision::Forbidden => Some(AppError::forbidden(
                "You are not allowed to access this resource.",
            )),
        };
        if let Some(error) = rejection {
            return Box::pin(async move { Ok(error.into_response()) });
        }
        // Standard Tower pattern: call the instance that was driven to readiness.
        let clone = self.inner.clone();
        let mut ready = std::mem::replace(&mut self.inner, clone);
        Box::pin(async move { ready.call(Request::from_parts(parts, body)).await })
    }
}
