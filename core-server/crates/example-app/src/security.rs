use serde::Deserialize;
use std::collections::BTreeMap;
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::{self, AuthError, AuthorizationRequest};
use unvs::web::{ConfigError, GrantedPrivileges};

#[auth_policy]
pub struct BaseAuthController {
    provider: Arc<dyn AuthenticationProvider>,
}

impl BaseAuthController {
    pub async fn authenticate(
        &self,
        context: &RequestContext,
    ) -> Result<AuthenticatedIdentity, AppError> {
        self.provider.authenticate(context).await
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoUser {
    pub subject: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub tenant: Option<String>,
    #[serde(default)]
    pub views: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemoAuthSettings {
    #[serde(default)]
    pub tokens: BTreeMap<String, DemoUser>,
    #[serde(default)]
    pub roles: BTreeMap<String, Vec<String>>,
}

impl DemoAuthSettings {
    pub fn from_config(config: &Config) -> Result<Self, ConfigError> {
        Ok(config.get_opt::<Self>("auth")?.unwrap_or_default())
    }
}

pub struct DemoTokenAuthentication {
    tokens: BTreeMap<String, DemoUser>,
}

impl DemoTokenAuthentication {
    pub fn new(settings: &DemoAuthSettings) -> Self {
        Self {
            tokens: settings.tokens.clone(),
        }
    }

    fn identify(&self, token: &str) -> Result<AuthenticatedIdentity, AppError> {
        let user = self.tokens.get(token).ok_or_else(|| {
            AppError::from(AuthError::InvalidToken("the token is not recognised"))
        })?;
        let mut identity = AuthenticatedIdentity::new(user.subject.clone(), "demo-token")
            .with_claim("roles", serde_json::json!(user.roles))
            .with_claim("views", serde_json::json!(user.views));
        if let Some(tenant) = &user.tenant {
            identity = identity.with_claim("tenant", tenant.clone());
        }
        Ok(identity)
    }
}

impl AuthenticationProvider for DemoTokenAuthentication {
    fn authenticate<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<AuthenticatedIdentity, AppError>> {
        let result = security::bearer_token(context)
            .map_err(AppError::from)
            .and_then(|token| self.identify(token));
        Box::pin(std::future::ready(result))
    }
}

pub struct RoleAuthorization {
    roles: BTreeMap<String, Vec<String>>,
}

impl RoleAuthorization {
    pub fn new(settings: &DemoAuthSettings) -> Self {
        Self {
            roles: settings.roles.clone(),
        }
    }

    pub fn grants(&self, roles: &[String], resource: &str) -> GrantedPrivileges {
        let mut granted = GrantedPrivileges::default();
        let entries = roles
            .iter()
            .filter_map(|role| self.roles.get(role))
            .flatten();
        for entry in entries {
            let Some((scope, action)) = entry.rsplit_once('.') else {
                granted.grant_custom(entry.clone());
                continue;
            };
            if scope != resource && scope != "*" {
                continue;
            }
            match action {
                "*" => granted.grant(PrivilegeFlags::ALL),
                "write" => granted.grant(PrivilegeFlags::WRITE),
                other => {
                    if let Some(privilege) = Privilege::ALL.into_iter().find(|p| p.key() == other) {
                        granted.grant(privilege.flag());
                    }
                }
            }
        }
        granted
    }
}

impl AuthorizationProvider for RoleAuthorization {
    fn authorize<'a>(
        &'a self,
        request: AuthorizationRequest<'a>,
    ) -> BoxFuture<'a, Result<GrantedPrivileges, AppError>> {
        let roles = request.identity.claim_values("roles");
        Box::pin(std::future::ready(Ok(
            self.grants(&roles, request.endpoint.resource)
        )))
    }
}
