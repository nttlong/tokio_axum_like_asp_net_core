use unvs::web::prelude::*;
#[dto]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
}

#[dto(input)]
#[serde(rename_all = "camelCase")]
pub struct CreateDocument {
    pub display_name: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[dto(output)]
pub struct DocumentView {
    pub id: u64,
    pub name: String,
}

#[derive(Clone)]
pub struct AppRequestData {
    pub tenant_id: i64,
    pub view_id: Option<String>,
}

#[injectable]
pub struct AppInitializer;

impl ContextInitializer<AppRequestData> for AppInitializer {
    fn initialize<'a>(
        &'a self,
        context: &'a RequestContext,
    ) -> unvs::web::di::BoxFuture<'a, Result<AppRequestData, AppError>> {
        Box::pin(async move {
            Ok(AppRequestData {
                tenant_id: 1,
                view_id: context.header("x-view-id").map(str::to_owned),
            })
        })
    }
}

#[controller("/api/documents", resource = "documents")]
pub struct DocumentsController;

#[routes]
impl DocumentsController {
    #[route(path = "/upload", methods = [POST])]
    #[upload(
        data = "document",
        attachments(required = true, min_count = 1, max_count = 5, max_size = "5MB", extensions = ["pdf", "png"], media_types = ["application/pdf", "image/*"]),
        thumbnail(max_count = 1, max_size = "512KB")
    )]
    pub async fn upload(
        &self,
        ctx: RequestContext<AppRequestData>,
        input: UploadRequest<CreateDocument>,
    ) -> Result<DocumentView, AppError> {
        let _ = ctx.data().tenant_id;
        let _ = input.files.get_all("attachments").len();
        Ok(DocumentView {
            id: 1,
            name: input.data.display_name,
        })
    }

    #[route(path = "/raw", methods = [POST])]
    #[upload(file(required = true))]
    pub async fn raw(&self, input: UploadRequest) -> Result<(), AppError> {
        let _ = input.files.require("file")?;
        Ok(())
    }

    #[route(path = "/{id}/download", methods = [GET])]
    pub async fn download(&self, id: u64) -> Result<FileResponse, AppError> {
        let _ = id;
        Ok(FileResponse::download(MemoryFile::new(b"hello".to_vec()).with_name("a.txt")))
    }

    #[route(path = "/page", methods = [GET])]
    pub async fn page(&self, ctx: RequestContext<AppRequestData>) -> Page<DocumentView> {
        let _ = ctx.data().view_id.as_deref();
        Page {
            items: Vec::new(),
            total: 0,
        }
    }
}

fn main() {
    let endpoints = <DocumentsController as Routes<AppRequestData>>::endpoints();
    assert_eq!(endpoints.len(), 4);
    assert_eq!(<DocumentsController as Controller>::RESOURCE, "documents");
    let mut server = Server::<AppRequestData>::new("127.0.0.1", 0);
    server
        .context_initializer::<AppInitializer>()
        .add_controller::<DocumentsController>();
}
