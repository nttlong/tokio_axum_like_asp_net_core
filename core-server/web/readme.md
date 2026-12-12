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

To protect the API, add `#[authorize(YourAuthPolicy)]` to the controller or to one handler, and `#[privileges]` to handlers that need privileges; see `crates/example-app` for a full application with authentication, uploads and downloads.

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
