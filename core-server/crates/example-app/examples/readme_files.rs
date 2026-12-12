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
