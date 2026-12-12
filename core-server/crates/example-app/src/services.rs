//! Services resolved through dependency injection.

use crate::dto::{SearchUserInput, SearchUserOutput, User};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Mockable user-search interface. `#[async_trait]` makes the async method object-safe at the
/// cost of one boxed future and one dynamic call per invocation.
#[async_trait::async_trait]
pub trait IUserService: Send + Sync {
    /// Searches a user by name.
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput;
}

/// Request-scoped user search service.
#[derive(Debug, Default)]
pub struct UserService;

impl UserService {
    /// Creates the service.
    pub fn new() -> Self {
        Self
    }

    /// Sample search: returns id 100 and echoes the requested name.
    pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        SearchUserOutput {
            id: 100,
            name: input.name,
        }
    }
}

#[async_trait::async_trait]
impl IUserService for UserService {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        UserService::search(self, input).await
    }
}

/// Singleton role service (present to demonstrate multiple injections).
#[derive(Debug, Default)]
pub struct RoleService;

impl RoleService {
    /// Creates the service.
    pub fn new() -> Self {
        Self
    }

    /// Roles granted to every user in this sample.
    pub fn default_roles(&self) -> &'static [&'static str] {
        &["user"]
    }
}

/// Why a store write was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// Another user already has this e-mail address.
    DuplicateEmail,
    /// No user has this id.
    NotFound,
}

/// In-memory user store (singleton). The lock is synchronous and is never held across an
/// `.await`; each operation is a short critical section.
#[derive(Debug, Default)]
pub struct UserStore {
    state: Mutex<StoreState>,
}

#[derive(Debug, Default)]
struct StoreState {
    users: BTreeMap<i64, User>,
    next_id: i64,
}

impl UserStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StoreState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Looks a user up.
    pub fn get(&self, id: i64) -> Option<User> {
        self.lock().users.get(&id).cloned()
    }

    /// Adds a user with a fresh id.
    pub fn create(&self, name: String, email: String) -> Result<User, StoreError> {
        let mut state = self.lock();
        if state.users.values().any(|u| u.email == email) {
            return Err(StoreError::DuplicateEmail);
        }
        state.next_id += 1;
        let user = User {
            id: state.next_id,
            name,
            email,
        };
        state.users.insert(user.id, user.clone());
        Ok(user)
    }

    /// Replaces name and e-mail of an existing user (`None` keeps the current value).
    pub fn update(
        &self,
        id: i64,
        name: Option<String>,
        email: Option<String>,
    ) -> Result<User, StoreError> {
        let mut state = self.lock();
        if let Some(email) = &email
            && state
                .users
                .values()
                .any(|u| u.id != id && &u.email == email)
        {
            return Err(StoreError::DuplicateEmail);
        }
        let user = state.users.get_mut(&id).ok_or(StoreError::NotFound)?;
        if let Some(name) = name {
            user.name = name;
        }
        if let Some(email) = email {
            user.email = email;
        }
        Ok(user.clone())
    }

    /// Removes a user; `false` if it did not exist.
    pub fn delete(&self, id: i64) -> bool {
        self.lock().users.remove(&id).is_some()
    }

    /// Number of users.
    pub fn count(&self) -> usize {
        self.lock().users.len()
    }
}
