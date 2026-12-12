use crate::dto::{
    CreateOrderInput, CreateOrderOutput, Order, SearchUserInput, SearchUserOutput, User,
};
use bytes::Bytes;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use unvs::web::prelude::*;
use unvs::web::{ContextError, RequestContextAccessor};

#[injectable]
pub struct GreetService;

impl GreetService {
    pub fn greet(&self, name: &str) -> String {
        format!("Hello {name}")
    }
}

#[async_trait::async_trait]
pub trait IUserService: Send + Sync {
    async fn search(&self, input: SearchUserInput) -> SearchUserOutput;
}

#[injectable]
pub struct UserService;

impl UserService {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    DuplicateEmail,
    NotFound,
}

#[derive(Debug, Default)]
struct StoreState {
    users: BTreeMap<i64, User>,
    next_id: i64,
}

#[injectable]
pub struct UserStore {
    #[no_inject]
    state: Mutex<StoreState>,
}

impl UserStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, StoreState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn get(&self, id: i64) -> Option<User> {
        self.lock().users.get(&id).cloned()
    }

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

    pub fn delete(&self, id: i64) -> bool {
        self.lock().users.remove(&id).is_some()
    }

    pub fn count(&self) -> usize {
        self.lock().users.len()
    }

    pub fn list(&self) -> Vec<User> {
        self.lock().users.values().cloned().collect()
    }
}

#[injectable]
pub struct AuditService {
    context: Arc<RequestContextAccessor>,
}

impl AuditService {
    pub fn record(&self) -> Result<String, ContextError> {
        let context = self.context.current()?;
        Ok(format!(
            "{} {} {}",
            context.request_id(),
            context.method(),
            context.relative_url()
        ))
    }
}

#[injectable]
pub struct OrderValidator;

impl OrderValidator {
    pub fn validate(&self, input: &CreateOrderInput) -> Result<(), AppError> {
        let mut errors = ValidationErrors::new();
        if input.customer.trim().is_empty() {
            errors.add("customer", "Customer is required.");
        }
        if input.items.is_empty() {
            errors.add("items", "At least one item is required.");
        }
        for (index, item) in input.items.iter().enumerate() {
            if item.sku.trim().is_empty() {
                errors.add(format!("items[{index}].sku"), "SKU is required.");
            }
            if item.quantity == 0 {
                errors.add(
                    format!("items[{index}].quantity"),
                    "Quantity must be at least 1.",
                );
            }
        }
        errors.into_result()
    }
}

#[injectable]
pub struct OrderService {
    validator: Arc<OrderValidator>,
    context: Arc<RequestContextAccessor>,
    #[no_inject]
    orders: Mutex<BTreeMap<u64, Order>>,
    #[no_inject]
    next_id: AtomicU64,
}

impl OrderService {
    pub async fn create(&self, input: CreateOrderInput) -> Result<CreateOrderOutput, AppError> {
        self.validator.validate(&input)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let request_id = self
            .context
            .current()
            .ok()
            .map(|c| c.request_id().to_owned());
        let order = Order {
            id,
            customer: input.customer,
            items: input.items,
            request_id,
        };
        self.orders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, order);
        Ok(CreateOrderOutput {
            id,
            location: format!("/api/orders/{id}"),
        })
    }

    pub async fn get(&self, id: u64) -> Result<Order, AppError> {
        self.orders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .cloned()
            .ok_or_else(|| AppError::not_found(format!("Order {id} does not exist.")))
    }
}

pub struct FileService {
    root: PathBuf,
}

impl FileService {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn checked(name: &str) -> Result<&str, AppError> {
        match unvs::web::upload::sanitize_file_name(name) {
            Some(safe) if safe == name => Ok(name),
            _ => Err(AppError::not_found(format!("File {name} does not exist."))),
        }
    }

    pub async fn save(&self, name: &str, data: Bytes) -> Result<(), AppError> {
        let name = Self::checked(name)?;
        tokio::fs::create_dir_all(&self.root).await?;
        tokio::fs::write(self.root.join(name), data).await?;
        Ok(())
    }

    pub async fn load(&self, name: &str) -> Result<Bytes, AppError> {
        let name = Self::checked(name)?;
        match tokio::fs::read(self.root.join(name)).await {
            Ok(data) => Ok(Bytes::from(data)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(AppError::not_found(format!("File {name} does not exist.")))
            }
            Err(error) => Err(AppError::internal(error)),
        }
    }

    pub async fn save_upload(&self, name: &str, file: &UploadFile) -> Result<(), AppError> {
        let name = Self::checked(name)?;
        tokio::fs::create_dir_all(&self.root).await?;
        let target = self.root.join(name);
        if tokio::fs::try_exists(&target).await? {
            tokio::fs::remove_file(&target).await?;
        }
        file.save_to(&self.root, name).await?;
        Ok(())
    }

    pub async fn open(&self, name: &str) -> Result<LocalFile, AppError> {
        let name = Self::checked(name)?;
        LocalFile::open_in(&self.root, name)
            .await
            .map_err(|_| AppError::not_found(format!("File {name} does not exist.")))
    }

    pub async fn list(&self) -> Result<Vec<String>, AppError> {
        let mut names = Vec::new();
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(names),
            Err(error) => return Err(AppError::internal(error)),
        };
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await?.is_file() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok(names)
    }
}
