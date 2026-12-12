#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use unvs::web::di::BoxFuture;
use unvs::web::prelude::*;
use unvs::web::security::AuthorizationRequest;
use unvs::web::{GrantedPrivileges, PrivilegeRequirement};

#[derive(Default)]
pub struct ClaimsAuthorization {
    roles: BTreeMap<String, Vec<String>>,
    require_privileges: bool,
}

impl ClaimsAuthorization {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_role(mut self, role: &str, permissions: &[&str]) -> Self {
        self.roles.insert(
            role.to_owned(),
            permissions.iter().map(|p| (*p).to_owned()).collect(),
        );
        self
    }

    pub fn requiring_privileges(mut self) -> Self {
        self.require_privileges = true;
        self
    }

    pub fn grants(
        &self,
        identity: &AuthenticatedIdentity,
        resource: &str,
        requirement: Option<&PrivilegeRequirement>,
    ) -> GrantedPrivileges {
        let mut effective: BTreeSet<String> =
            identity.claim_values("permissions").into_iter().collect();
        for role in identity.claim_values("roles") {
            if let Some(permissions) = self.roles.get(&role) {
                effective.extend(permissions.iter().cloned());
            }
        }
        let mut granted = GrantedPrivileges::default();
        for value in &effective {
            let Some((scope, action)) = value.rsplit_once('.') else {
                continue;
            };
            if scope != resource && scope != "*" {
                continue;
            }
            match action {
                "*" => granted.grant(PrivilegeFlags::ALL),
                "write" => granted.grant(PrivilegeFlags::WRITE),
                other => {
                    if let Some(p) = Privilege::ALL.into_iter().find(|p| p.key() == other) {
                        granted.grant(p.flag());
                    }
                }
            }
        }
        if let Some(requirement) = requirement {
            for custom in requirement.custom {
                if effective.contains(*custom) {
                    granted.grant_custom(*custom);
                }
            }
        }
        granted
    }
}

impl AuthorizationProvider for ClaimsAuthorization {
    fn authorize<'a>(
        &'a self,
        request: AuthorizationRequest<'a>,
    ) -> BoxFuture<'a, Result<GrantedPrivileges, AppError>> {
        Box::pin(std::future::ready(Ok(self.grants(
            request.identity,
            request.endpoint.resource,
            request.requirement,
        ))))
    }

    fn requires_privileges(&self) -> bool {
        self.require_privileges
    }
}
