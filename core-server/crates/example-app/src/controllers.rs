use crate::context::AppRequestData;
use crate::dto::{
    AdminStats, CreateOrderInput, CreateOrderOutput, CreateUserInput, DocumentMetadata,
    DocumentOutput, FileList, HelloInput, HelloOutput, Order, PatchUserInput, RequestInfo,
    SearchUserInput, SearchUserOutput, UpdateUserInput, UploadOutput, UrlOutput, User,
};
use crate::services::{
    AuditService, FileService, GreetService, IUserService, OrderService, StoreError, UserStore,
};
use bytes::{Bytes, BytesMut};
use unvs::web::RequestContextAccessor;
use unvs::web::prelude::*;

#[controller("/api/users")]
pub struct UserController {
    greet: Arc<GreetService>,
    users: Arc<dyn IUserService>,
    store: Arc<UserStore>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl UserController {
    #[route(path = "/hello", methods = [GET, POST])]
    pub async fn hello(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: self.greet.greet(&input.name),
        }
    }

    #[route(path = "/url", methods = [GET])]
    pub async fn url(&self) -> Result<UrlOutput, AppError> {
        let ctx = self.context.current()?;
        Ok(UrlOutput {
            url: ctx.relative_url().to_owned(),
        })
    }

    #[route(path = "/search", methods = [GET, POST])]
    pub async fn search(&self, input: SearchUserInput) -> SearchUserOutput {
        self.users.search(input).await
    }

    #[route(path = "/lookup", methods = [POST], input = query)]
    pub async fn lookup(&self, input: SearchUserInput) -> SearchUserOutput {
        self.users.search(input).await
    }

    #[route(path = "/greetings", methods = [POST], status = 202)]
    pub async fn queue_greeting(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: self.greet.greet(&input.name),
        }
    }

    #[route(
        path = "/greeting.txt",
        methods = [GET],
        content_type = "text/plain; charset=utf-8"
    )]
    pub async fn greeting_text(&self, input: HelloInput) -> String {
        self.greet.greet(&input.name)
    }

    #[route(path = "/count", methods = [GET])]
    pub async fn count(&self) -> AdminStats {
        AdminStats {
            users: self.store.count(),
        }
    }

    #[route(path = "/{id}", methods = [GET])]
    pub async fn get_user(&self, id: i64) -> Result<User, AppError> {
        self.store.get(id).ok_or_else(|| not_found(id))
    }

    #[route(path = "/{id}/greeting/{language}", methods = [GET])]
    pub async fn localized_greeting(
        &self,
        id: i64,
        language: String,
    ) -> Result<HelloOutput, AppError> {
        let user = self.store.get(id).ok_or_else(|| not_found(id))?;
        let message = match language.as_str() {
            "en" => self.greet.greet(&user.name),
            "vi" => format!("Xin chao {}", user.name),
            other => {
                return Err(AppError::bad_request(format!(
                    "Language '{other}' is not supported."
                )));
            }
        };
        Ok(HelloOutput { message })
    }

    #[route(path = "/", methods = [POST])]
    pub async fn create_user(&self, input: CreateUserInput) -> Result<Created<User>, AppError> {
        validate(Some(&input.name), Some(&input.email))?;
        self.store
            .create(input.name, input.email)
            .map(Created)
            .map_err(store_error)
    }

    #[route(path = "/{id}", methods = [PUT])]
    pub async fn update_user(&self, id: i64, input: UpdateUserInput) -> Result<User, AppError> {
        validate(Some(&input.name), Some(&input.email))?;
        self.store
            .update(id, Some(input.name), Some(input.email))
            .map_err(|e| match e {
                StoreError::NotFound => not_found(id),
                other => store_error(other),
            })
    }

    #[route(path = "/{id}", methods = [PATCH])]
    pub async fn patch_user(&self, id: i64, input: PatchUserInput) -> Result<User, AppError> {
        validate(input.name.as_ref(), input.email.as_ref())?;
        self.store
            .update(id, input.name, input.email)
            .map_err(|e| match e {
                StoreError::NotFound => not_found(id),
                other => store_error(other),
            })
    }

    #[route(path = "/{id}", methods = [DELETE])]
    pub async fn delete_user(&self, id: i64) -> Result<(), AppError> {
        if self.store.delete(id) {
            Ok(())
        } else {
            Err(not_found(id))
        }
    }
}

#[controller("/api/diagnostics")]
pub struct DiagnosticsController {
    audit: Arc<AuditService>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl DiagnosticsController {
    #[route(path = "/request", methods = [GET, POST])]
    pub async fn request_info(&self) -> Result<RequestInfo, AppError> {
        let context = self.context.current()?;
        Ok(RequestInfo {
            request_id: context.request_id().to_owned(),
            method: context.method().to_string(),
            relative_url: context.relative_url().to_owned(),
            matched_route: context.matched_route().map(str::to_owned),
            content_type: context.content_type().map(str::to_owned),
            body_bytes: context.buffered_body().map_or(0, |b| b.len()),
            client_ip: context.client_ip().map(|ip| ip.to_string()),
            audit: self.audit.record()?,
        })
    }
}

#[controller("/admin")]
pub struct AdminController {
    store: Arc<UserStore>,
}

#[routes]
impl AdminController {
    #[route(path = "/stats", methods = [GET])]
    pub async fn stats(&self) -> AdminStats {
        AdminStats {
            users: self.store.count(),
        }
    }
}

#[controller("/api/orders")]
pub struct OrderController {
    service: Arc<OrderService>,
}

#[routes]
impl OrderController {
    #[route(path = "/create", methods = [POST], status = 201)]
    pub async fn create(&self, input: CreateOrderInput) -> Result<CreateOrderOutput, AppError> {
        self.service.create(input).await
    }

    #[route(path = "/{id}", methods = [GET])]
    pub async fn get(&self, id: u64) -> Result<Order, AppError> {
        self.service.get(id).await
    }
}

#[controller("/api/files")]
pub struct FileController {
    files: Arc<FileService>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl FileController {
    #[route(path = "/{name}", methods = [PUT], body = stream)]
    pub async fn upload(&self, name: String) -> Result<UploadOutput, AppError> {
        let mut stream = self.context.current()?.take_body_stream()?;
        let mut data = BytesMut::new();
        let mut chunks = 0;
        while let Some(chunk) = stream.next_chunk().await? {
            chunks += 1;
            data.extend_from_slice(&chunk);
        }
        let bytes = data.len();
        self.files.save(&name, data.freeze()).await?;
        Ok(UploadOutput {
            name,
            bytes,
            chunks,
        })
    }

    #[route(
        path = "/{name}",
        methods = [GET],
        content_type = "application/octet-stream"
    )]
    pub async fn download(&self, name: String) -> Result<Bytes, AppError> {
        self.files.load(&name).await
    }

    #[route(path = "/", methods = [GET])]
    pub async fn list(&self) -> Result<FileList, AppError> {
        Ok(FileList {
            files: self.files.list().await?,
        })
    }
}

fn validate(name: Option<&String>, email: Option<&String>) -> Result<(), AppError> {
    let mut errors = ValidationErrors::new();
    if let Some(name) = name {
        if name.trim().is_empty() {
            errors.add("name", "Name is required.");
        } else if name.chars().count() > 100 {
            errors.add("name", "Name must be at most 100 characters.");
        }
    }
    if let Some(email) = email {
        if email.trim().is_empty() {
            errors.add("email", "Email is required.");
        } else if !email.contains('@') {
            errors.add("email", "Email must contain '@'.");
        }
    }
    errors.into_result()
}

fn not_found(id: i64) -> AppError {
    AppError::not_found(format!("User {id} does not exist."))
}

fn store_error(error: StoreError) -> AppError {
    match error {
        StoreError::DuplicateEmail => AppError::conflict("A user with this email already exists."),
        StoreError::NotFound => AppError::not_found("The user does not exist."),
    }
}

#[controller("/api/secure/users", resource = "users")]
#[authorize(crate::security::BaseAuthController)]
#[authorize(crate::context::ViewAccessPolicy)]
pub struct SecureUsersController {
    store: Arc<UserStore>,
}

#[routes]
impl SecureUsersController {
    #[route(path = "/list", methods = [GET])]
    #[privileges]
    pub async fn list(&self) -> Result<Vec<User>, AppError> {
        Ok(self.store.list())
    }

    #[route(path = "/create", methods = [POST])]
    #[privileges]
    pub async fn create(&self, input: CreateUserInput) -> Result<Created<User>, AppError> {
        self.store
            .create(input.name, input.email)
            .map(Created)
            .map_err(store_error)
    }

    #[route(path = "/me", methods = [GET])]
    pub async fn me(&self, ctx: RequestContext<AppRequestData>) -> Result<String, AppError> {
        let subject = ctx.current_user()?.subject();
        Ok(match &ctx.data().tenant_id {
            Some(tenant) => format!("{subject}@{tenant}"),
            None => subject.to_owned(),
        })
    }
}

#[controller("/api/documents", resource = "documents")]
#[authorize(crate::security::BaseAuthController)]
#[authorize(crate::context::ViewAccessPolicy)]
pub struct DocumentController {
    files: Arc<FileService>,
}

#[routes]
impl DocumentController {
    #[route(path = "/", methods = [POST])]
    #[privileges]
    #[upload(
        data = "metadata",
        file(
            required = true,
            max_count = 1,
            max_size = "5MB",
            extensions = ["pdf", "txt", "png", "jpg"],
            media_types = ["application/pdf", "text/plain", "image/*"]
        )
    )]
    pub async fn create_document(
        &self,
        ctx: RequestContext<AppRequestData>,
        input: UploadRequest<DocumentMetadata>,
    ) -> Result<Created<DocumentOutput>, AppError> {
        let file = input.files.require("file")?;
        let name = file
            .file_name()
            .ok_or_else(|| AppError::bad_request("The uploaded file needs a usable name."))?
            .to_owned();
        self.files.save_upload(&name, file).await?;
        Ok(Created(DocumentOutput {
            name,
            title: input.data.title,
            size: file.size(),
            content_type: file.content_type().to_owned(),
            tenant: ctx.data().tenant_id.clone(),
            uploaded_by: ctx.current_user()?.subject().to_owned(),
        }))
    }

    #[route(path = "/{name}", methods = [GET])]
    #[privileges(READ)]
    pub async fn download(&self, name: String) -> Result<FileResponse, AppError> {
        Ok(FileResponse::download(self.files.open(&name).await?))
    }

    #[route(path = "/{name}/preview", methods = [GET])]
    #[privileges(READ)]
    pub async fn preview(&self, name: String) -> Result<FileResponse, AppError> {
        Ok(FileResponse::inline(self.files.open(&name).await?))
    }
}
