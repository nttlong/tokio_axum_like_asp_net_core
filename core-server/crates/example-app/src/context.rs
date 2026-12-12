use serde_json::Value;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{PolicyRequest, SecurityPolicy};

pub const TENANT_HEADER: &str = "x-tenant-id";
pub const VIEW_HEADER: &str = "x-view-id";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRequestData {
    pub tenant_id: Option<String>,
    pub view_id: Option<String>,
    pub locale: String,
}

#[injectable]
pub struct AppContextInitializer;

impl ContextInitializer<AppRequestData> for AppContextInitializer {
    fn initialize<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AppRequestData, AppError>> {
        Box::pin(std::future::ready(Self::read(context)))
    }
}

impl AppContextInitializer {
    fn read(context: &RequestContext) -> Result<AppRequestData, AppError> {
        let claimed = context
            .authenticated()
            .and_then(|identity| identity.claim("tenant"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let requested = context.header(TENANT_HEADER).map(str::to_owned);
        let tenant_id = match (claimed, requested) {
            (Some(claimed), Some(requested)) if claimed != requested => {
                return Err(AppError::forbidden(format!(
                    "The token is not valid for tenant `{requested}`."
                )));
            }
            (claimed, requested) => claimed.or(requested),
        };
        let view_id = match context.header(VIEW_HEADER) {
            Some(view) if !is_identifier(view) => {
                return Err(AppError::bad_request(format!(
                    "`{VIEW_HEADER}` must be a short identifier."
                )));
            }
            view => view.map(str::to_owned),
        };
        let locale = context
            .header("accept-language")
            .and_then(|value| value.split([',', ';']).next())
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 16)
            .unwrap_or("en")
            .to_owned();
        Ok(AppRequestData {
            tenant_id,
            view_id,
            locale,
        })
    }
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[injectable]
pub struct ViewAccessPolicy;

impl SecurityPolicy for ViewAccessPolicy {
    const AUTHENTICATES: bool = false;
    const REQUIRES_IDENTITY: bool = true;

    fn evaluate<'a>(&'a self, request: PolicyRequest<'a>) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(std::future::ready(Self::check(&request)))
    }
}

impl ViewAccessPolicy {
    fn check(request: &PolicyRequest<'_>) -> Result<(), AppError> {
        let Some(data) = request.data::<AppRequestData>() else {
            return Err(AppError::internal(std::io::Error::other(
                "ViewAccessPolicy needs the AppRequestData context initializer",
            )));
        };
        let Some(view) = data.data().view_id.as_deref() else {
            return Ok(());
        };
        let identity = request
            .identity()
            .ok_or_else(|| AppError::forbidden("View access needs an authenticated caller."))?;
        let granted = ["views", "roles"].into_iter().any(|claim| {
            identity
                .claim(claim)
                .and_then(Value::as_array)
                .is_some_and(|values| values.iter().any(|value| value == view || value == "admin"))
        });
        if granted {
            Ok(())
        } else {
            Err(AppError::forbidden(format!(
                "You do not have access to view `{view}`."
            )))
        }
    }
}
