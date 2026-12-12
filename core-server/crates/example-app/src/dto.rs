//! Request and response DTOs.

use serde::{Deserialize, Serialize};

/// Search input: `?name=...` for GET, `{"name": "..."}` for POST.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SearchUserInput {
    /// Name to search for.
    pub name: String,
}

/// Search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchUserOutput {
    /// User id.
    pub id: i64,
    /// User name.
    pub name: String,
}

/// A stored user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct User {
    /// Id assigned by the store.
    pub id: i64,
    /// Display name.
    pub name: String,
    /// Unique e-mail address.
    pub email: String,
}

/// `POST /api/users` body.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateUserInput {
    /// Display name (required, at most 100 characters).
    pub name: String,
    /// E-mail address (required, must contain `@`, unique).
    pub email: String,
}

/// `PUT /api/users/{id}` body: full replacement.
#[derive(Debug, Clone, Deserialize)]
pub struct UpdateUserInput {
    /// New display name.
    pub name: String,
    /// New e-mail address.
    pub email: String,
}

/// `PATCH /api/users/{id}` body: only the present fields change.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PatchUserInput {
    /// New display name.
    pub name: Option<String>,
    /// New e-mail address.
    pub email: Option<String>,
}

/// `GET /api/admin/stats` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdminStats {
    /// Number of stored users.
    pub users: usize,
}
