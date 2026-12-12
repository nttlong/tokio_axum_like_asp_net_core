# unvs::web

Controllers and handlers on Axum + Tokio. Add `unvs = { path = "<path to unvs>" }` and import `unvs::web::prelude::*`.

## Hello world

```rust
use unvs::web::prelude::*;

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[injectable]
pub struct GreetService;

impl GreetService {
    pub fn greet(&self, name: &str) -> String {
        format!("Hello {name}")
    }
}

#[controller("/api/users")]
pub struct UserController {
    greet: Arc<GreetService>,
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
}

#[dto(output)]
pub struct UrlOutput {
    pub url: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    server.load_config("application.yaml")?;
    provide!(server, GreetService);
    server.add_controller::<UserController>();
    server.run_async().await?;
    Ok(())
}
```

```text
curl "http://localhost:8080/api/users/hello?name=Ann"
{"message":"Hello Ann"}
```

## Product manager (CRUD)

```rust
use std::collections::BTreeMap;
use std::sync::Mutex;
use unvs::web::prelude::*;

#[dto(input)]
pub struct ProductInput {
    pub name: String,
    pub price: f64,
}

#[dto(output)]
#[derive(Clone)]
pub struct Product {
    pub id: u64,
    pub name: String,
    pub price: f64,
}

#[injectable]
pub struct ProductStore {
    #[no_inject]
    products: Mutex<BTreeMap<u64, Product>>,
}

impl ProductStore {
    fn save(&self, id: Option<u64>, input: ProductInput) -> Product {
        let mut products = self.products.lock().unwrap();
        let id = id.unwrap_or_else(|| products.keys().last().map_or(1, |last| last + 1));
        let product = Product {
            id,
            name: input.name,
            price: input.price,
        };
        products.insert(id, product.clone());
        product
    }
}

#[controller("/api/products")]
pub struct ProductController {
    store: Arc<ProductStore>,
}

#[routes]
impl ProductController {
    #[route(path = "/", methods = [GET])]
    pub async fn list(&self) -> Vec<Product> {
        self.store
            .products
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    #[route(path = "/{id}", methods = [GET])]
    pub async fn get(&self, id: u64) -> Result<Product, AppError> {
        let products = self.store.products.lock().unwrap();
        products
            .get(&id)
            .cloned()
            .ok_or_else(|| AppError::not_found(format!("Product {id} does not exist.")))
    }

    #[route(path = "/", methods = [POST])]
    pub async fn create(&self, input: ProductInput) -> Result<Created<Product>, AppError> {
        if input.name.trim().is_empty() {
            let mut errors = ValidationErrors::new();
            errors.add("name", "Name is required.");
            return Err(AppError::validation(errors));
        }
        Ok(Created(self.store.save(None, input)))
    }

    #[route(path = "/{id}", methods = [PUT])]
    pub async fn update(&self, id: u64, input: ProductInput) -> Result<Product, AppError> {
        self.get(id).await?;
        Ok(self.store.save(Some(id), input))
    }

    #[route(path = "/{id}", methods = [DELETE])]
    pub async fn delete(&self, id: u64) -> Result<(), AppError> {
        match self.store.products.lock().unwrap().remove(&id) {
            Some(_) => Ok(()),
            None => Err(AppError::not_found(format!("Product {id} does not exist."))),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    provide!(server, ProductStore);
    server.add_controller::<ProductController>();
    server.run_async().await?;
    Ok(())
}
```

```text
curl -X POST http://localhost:8080/api/products -H "content-type: application/json" -d '{"name":"Pen","price":1.5}'
201 {"id":1,"name":"Pen","price":1.5}

curl http://localhost:8080/api/products/1
curl -X PUT http://localhost:8080/api/products/1 -H "content-type: application/json" -d '{"name":"Pen","price":2.0}'
curl -X DELETE http://localhost:8080/api/products/1
204

curl http://localhost:8080/api/products/9
404 {"type":"/problems/resource-not-found","title":"Resource not found","status":404,"detail":"Product 9 does not exist."}
```

## Upload a file with a JSON object, download it, stream a file

```rust
use std::path::PathBuf;
use unvs::web::StreamFile;
use unvs::web::prelude::*;

#[dto(input)]
pub struct DocumentInfo {
    pub title: String,
    pub tags: Vec<String>,
}

#[dto(output)]
pub struct SavedDocument {
    pub name: String,
    pub title: String,
    pub tags: Vec<String>,
    pub size: u64,
    pub content_type: String,
}

#[controller("/api/files")]
pub struct FileController;

impl FileController {
    fn folder() -> PathBuf {
        std::env::temp_dir().join("unvs-readme-files")
    }
}

#[routes]
impl FileController {
    #[route(path = "/", methods = [POST])]
    #[upload(data = "info", file(required = true, max_count = 1, max_size = "10MB"))]
    pub async fn upload(
        &self,
        input: UploadRequest<DocumentInfo>,
    ) -> Result<Created<SavedDocument>, AppError> {
        let file = input.files.require("file")?;
        let name = file
            .file_name()
            .ok_or_else(|| AppError::bad_request("The file needs a name."))?
            .to_owned();
        tokio::fs::create_dir_all(Self::folder()).await?;
        file.save_to(&Self::folder(), &name).await?;
        Ok(Created(SavedDocument {
            name,
            title: input.data.title,
            tags: input.data.tags,
            size: file.size(),
            content_type: file.content_type().to_owned(),
        }))
    }

    #[route(path = "/{name}", methods = [GET])]
    pub async fn download(&self, name: String) -> Result<FileResponse, AppError> {
        let file = LocalFile::open_in(Self::folder(), &name)
            .await
            .map_err(|_| AppError::not_found(format!("File {name} does not exist.")))?;
        Ok(FileResponse::download(file))
    }

    #[route(path = "/stream/report.csv", methods = [GET])]
    pub async fn stream_report(&self) -> FileResponse {
        let rows = futures::stream::iter(
            (1..=100_000)
                .map(|n| Ok::<_, std::io::Error>(bytes::Bytes::from(format!("{n},item-{n}\n")))),
        );
        FileResponse::inline(StreamFile::new(rows, None).with_name("report.csv"))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    server.add_controller::<FileController>();
    server.run_async().await?;
    Ok(())
}
```

```text
curl -F "info={\"title\":\"Plan\",\"tags\":[\"q4\"]};type=application/json" -F "file=@plan.pdf" http://localhost:8080/api/files
201 {"name":"plan.pdf","title":"Plan","tags":["q4"],"size":48213,"content_type":"application/pdf"}

curl -O -J http://localhost:8080/api/files/plan.pdf
curl -r 0-99 http://localhost:8080/api/files/plan.pdf
206 (the first 100 bytes)

curl http://localhost:8080/api/files/stream/report.csv
(100000 rows, sent chunk by chunk)
```

The upload body is streamed to a temporary file, never held in memory; limits come from `#[upload(...)]` and `server.upload_settings(...)`. Downloads support `HEAD` and byte ranges.

## Authentication

There are two ways to require authentication; both run before the request body is read and before the handler. When `authenticate` returns an error the caller gets `401` and the handler never runs.

| Option | Scope | How |
|---|---|---|
| Middleware | every handler of the server | `server.use_auth::<ApiAuth>()` with `ApiAuth: AuthMiddleware` |
| Controller | every handler of one controller | `impl AuthController for MyController` |

Mark what does not need a login with `#[public]`: on a route method it skips authentication for that handler, on a `#[controller]` struct it skips the middleware for every handler of that controller. A controller that implements `AuthController` overrides the middleware for its handlers.

```rust
use unvs::web::AuthError;
use unvs::web::prelude::*;
use unvs::web::security::bearer_token;

pub struct UserClaim {
    pub username: String,
    pub role: String,
}

impl IntoIdentity for UserClaim {
    fn identity(&self) -> AuthenticatedIdentity {
        AuthenticatedIdentity::new(&self.username, "Bearer").with_claim("role", self.role.clone())
    }
}

#[injectable]
pub struct ApiAuth;

impl AuthMiddleware for ApiAuth {
    type Claims = UserClaim;

    async fn authenticate(&self, context: &RequestContext) -> Result<UserClaim, AppError> {
        let token = bearer_token(context)?;
        if token != "demo-token" {
            return Err(AuthError::InvalidToken("unknown token").into());
        }
        Ok(UserClaim {
            username: "demo-user".to_owned(),
            role: "admin".to_owned(),
        })
    }
}

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[controller("/api")]
pub struct HelloController;

#[routes]
impl HelloController {
    #[route(path = "/hello", methods = [GET])]
    pub async fn hello(&self, input: HelloInput, user: Claims<UserClaim>) -> HelloOutput {
        HelloOutput {
            message: format!("Hello {}, from {} ({})", input.name, user.username, user.role),
        }
    }

    #[route(path = "/ping", methods = [GET])]
    #[public]
    pub async fn ping(&self) -> &'static str {
        "pong"
    }
}

#[controller("/admin")]
pub struct AdminController;

impl AuthController for AdminController {
    type Claims = AuthenticatedIdentity;

    async fn authenticate(&self, context: &RequestContext) -> Result<AuthenticatedIdentity, AppError> {
        let token = bearer_token(context)?;
        if token != "admin-token" {
            return Err(AuthError::InvalidToken("not an admin token").into());
        }
        Ok(AuthenticatedIdentity::new("root", "Bearer"))
    }
}

#[routes]
impl AdminController {
    #[route(path = "/whoami", methods = [GET])]
    pub async fn whoami(&self, user: Claims<AuthenticatedIdentity>) -> String {
        user.subject().to_owned()
    }
}

#[controller("/health")]
#[public]
pub struct HealthController;

#[routes]
impl HealthController {
    #[route(path = "/", methods = [GET])]
    pub async fn health(&self) -> &'static str {
        "ok"
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    server.use_auth::<ApiAuth>();
    server.add_controller::<HelloController>();
    server.add_controller::<AdminController>();
    server.add_controller::<HealthController>();
    server.run_async().await?;
    Ok(())
}
```

```text
curl "http://localhost:8080/api/hello?name=Ann"
401 {"type":"/problems/authentication-required","title":"Authentication required","status":401,"detail":"Bearer credentials are required to access this resource."}

curl -H "Authorization: Bearer wrong" "http://localhost:8080/api/hello?name=Ann"
401 {"type":"/problems/authentication-required","title":"Authentication required","status":401,"detail":"The access token was rejected: unknown token."}

curl -H "Authorization: Bearer demo-token" "http://localhost:8080/api/hello?name=Ann"
200 {"message":"Hello Ann, from demo-user (admin)"}

curl http://localhost:8080/api/ping
200 "pong"

curl http://localhost:8080/health
200 "ok"

curl -H "Authorization: Bearer demo-token" http://localhost:8080/admin/whoami
401 (AdminController authenticates itself and only accepts admin-token)

curl -H "Authorization: Bearer admin-token" http://localhost:8080/admin/whoami
200 "root"
```

| Piece | Purpose |
|---|---|
| `AuthMiddleware` | Server-wide authentication, registered with `server.use_auth::<T>()`; `T` is created through DI, so it can have `Arc<...>` dependencies |
| `AuthController` | Authentication for one controller; dependencies are the controller's fields |
| `#[public]` on a route | That handler needs no login: no middleware, no controller authentication or policies |
| `#[public]` on a controller | Its handlers skip the middleware; a route can still add its own `#[authorize(...)]` |
| `type Claims` | What `authenticate` returns; any `Send + Sync + 'static` type that implements `IntoIdentity` |
| `IntoIdentity` | Turns the claims into the framework identity used by privileges and `context.authenticated()` |
| `Claims<T>` handler parameter | The claims returned by `authenticate` for this request; read fields directly (`user.username`) |
| `type Claims = AuthenticatedIdentity` | Use when no custom claims are needed; `IntoIdentity` is already implemented for it |

`authenticate` receives the request context, so it can read headers (`bearer_token(context)`, `context.headers()`), cookies (`context.cookie("sid")`) or the client address.

Rules:

- A handler has one authentication: a controller's `AuthController` or `#[authorize(SomeAuthPolicy)]` replaces the middleware for that controller. Implementing `AuthController` and declaring an `#[auth_policy]` on the same controller is a compile error.
- `#[public]` on a route cannot be combined with `#[privileges(...)]` or `#[authorize(...)]`; a `#[public]` controller cannot implement `AuthController` or declare `#[authorize(...)]`. These are compile errors.
- `#[privileges(...)]` and identity-based policies run after authentication. A route that needs them but has nothing that authenticates it (no middleware, no controller authentication, or `#[public]`) fails at `server.build()` with a message naming the route. Privileges also need an `AuthorizationProvider` bound on the server.
- Swagger shows a lock on every authenticated route and none on `#[public]` ones; use **Authorize** in Swagger UI to send the bearer token.

Reusable policies can still be written once as an `#[auth_policy]` and attached with `#[authorize(YourAuthPolicy)]`; see `crates/example-app` for a full application with policies, privileges, uploads and downloads.

## Startup, environment and Swagger

When the server is listening it prints its address. In the Development environment it also prints the Swagger and problem-docs links:

```text
Now listening on: http://localhost:8080
Hosting environment: Development
Swagger UI: http://localhost:8080/swagger
Problem docs: http://localhost:8080/problems
Press Ctrl+C to shut down.
```

The environment is the first of: `server.environment("Production")`, the `server.environment` setting in the configuration, the `APP_ENV` environment variable; otherwise `Development` in debug builds and `Production` in release builds. `Application::environment()` and `is_development()` report it.

Swagger is generated from the controllers and DTOs you already declare; there are no Swagger annotations to write.

| Item | Default | Change with |
|---|---|---|
| Swagger UI | `/swagger`, on in Development, off otherwise | `server.swagger(true)` / `server.swagger(false)` |
| OpenAPI document | `/openapi.json` (OpenAPI 3.1, built once at startup) | `server.swagger_settings(SwaggerSettings { title, version, openapi_path, ui_path, .. })` |
| Operation summary | the `///` doc comment on the route method | |
| Tags | the controller name | |
| Lock icon | every authenticated route; none on `#[public]` | |
| Problem docs | `/problems`, always on | `server.problem_docs(false)` |

Query DTOs are listed as query parameters, JSON DTOs as the request body, `input = form` DTOs as `application/x-www-form-urlencoded`, upload routes as `multipart/form-data`.

### Signing in from Swagger

Declare which sign-in methods the **Authorize** dialog offers with `server.swagger_login(...)`; every authenticated route accepts any of them. Without a call, Swagger offers a bearer-token field. The framework only describes the methods to Swagger and gives helpers to read the credentials; checking them is your `AuthMiddleware` / `AuthController`.

| `SwaggerLogin::` | What Swagger shows | What your server receives | Read it with |
|---|---|---|---|
| `password("/auth/token")` | username + password form | `POST /auth/token` form `grant_type=password&username=..&password=..`, then `Authorization: Bearer <access_token>` | `TokenRequest` (route with `input = form`), then `bearer_token(context)` |
| `client_credentials("/auth/token")` | client id + secret | `POST /auth/token` form `grant_type=client_credentials&client_id=..&client_secret=..`, then bearer | same |
| `authorization_code(authorize_url, token_url)` | redirect to your identity provider (PKCE) | bearer token from the provider | `bearer_token(context)` |
| `openid_connect(discovery_url)` | the provider's flows from its discovery document | bearer token | `bearer_token(context)` |
| `bearer()` / `jwt()` | token field | `Authorization: Bearer <token>` | `bearer_token(context)` |
| `basic()` | username + password | `Authorization: Basic base64(user:pass)` on every request | `basic_credentials(context)` → `username`, `password` |
| `api_key(name, ApiKeyIn::Header \| Query \| Cookie)` | key field | the key in that header, query parameter or cookie | `api_key(context, name, location)` |

OAuth2 methods take `.scope("read", "Read data")` and `.refresh_url(url)`; `server.swagger_client_id("swagger-ui")` sets the client id Swagger sends. The redirect page for the authorization-code flow is served at `/swagger/oauth2-redirect.html`; register `http://<host>/swagger/oauth2-redirect.html` as a redirect URI at your identity provider.

For the token endpoint, take `unvs::web::security::TokenRequest` as the input of a `#[public]` route declared with `input = form` and return `TokenResponse::bearer(token).expires_in(3600)`; Swagger stores the returned `access_token` and sends it as a bearer token. `authorization_scheme(context)` returns `basic`, `bearer`, … (or `None`) so one `AuthMiddleware` can accept several methods. Passwords and secrets in `TokenRequest` are `Secret` values: `password.expose()` reads them and they never appear in `Debug` output. `web-example` accepts all of password, client credentials, bearer, basic and `X-API-Key`. The Swagger UI page loads its scripts from the jsDelivr CDN, so the browser needs internet access to show it; `/openapi.json` works offline.

See `web-example` for a small runnable application that uses the authentication middleware, a controller with its own authentication, `#[public]` routes and Swagger.

## Error types

| Type | Status | Title |
|---|---:|---|
| `/problems/validation-error` | 400 | Validation failed |
| `/problems/invalid-query` | 400 | Invalid query string |
| `/problems/malformed-json` | 400 | Malformed JSON body |
| `/problems/invalid-path-parameter` | 400 | Invalid path parameter |
| `/problems/invalid-request-body` | 400 | Unreadable request body |
| `/problems/authentication-required` | 401 | Authentication required |
| `/problems/access-denied` | 403 | Access denied |
| `/problems/authentication-unavailable` | 503 | Authentication service unavailable |
| `/problems/resource-not-found` | 404 | Resource not found |
| `/problems/conflict` | 409 | Conflict |
| `/problems/payload-too-large` | 413 | Request body too large |
| `/problems/unsupported-media-type` | 415 | Unsupported media type |
| `/problems/incompatible-json` | 422 | JSON body does not match the expected shape |
| `/problems/malformed-multipart` | 400 | Malformed multipart body |
| `/problems/upload-rejected` | 422 | Upload rejected |
| `/problems/unsupported-file-type` | 415 | Unsupported file type |
| `/problems/file-too-large` | 413 | Upload too large |
| `/problems/upload-timeout` | 408 | Upload timed out |
| `/problems/upload-capacity-exhausted` | 503 | Upload capacity exhausted |
| `/problems/range-not-satisfiable` | 416 | Range not satisfiable |
