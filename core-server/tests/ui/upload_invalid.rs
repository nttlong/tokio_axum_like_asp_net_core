use unvs::web::prelude::*;

#[dto(input)]
pub struct Info {
    pub name: String,
}

#[controller("/files")]
struct Files;

#[routes]
impl Files {
    #[route(path = "/a", methods = [POST])]
    #[upload(avatar(required = false, min_count = 1))]
    async fn a(&self, input: UploadRequest<Info>) {
        let _ = input;
    }

    #[route(path = "/b", methods = [POST])]
    #[upload(docs(min_count = 3, max_count = 2))]
    async fn b(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/c", methods = [POST])]
    #[upload(docs(max_size = "5XB"))]
    async fn c(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/d", methods = [POST])]
    #[upload(docs(extensions = []))]
    async fn d(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/e", methods = [POST])]
    #[upload(data(max_count = 1))]
    async fn e(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/f", methods = [GET])]
    #[upload(docs(max_count = 1))]
    async fn f(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/g", methods = [POST])]
    #[upload(docs(max_count = 1))]
    async fn g(&self) {}

    #[route(path = "/h", methods = [POST])]
    async fn h(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/i", methods = [POST])]
    #[upload(docs(max_count = 1), docs(max_count = 2))]
    async fn i(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/j", methods = [POST])]
    #[upload(docs(max_count = 0))]
    async fn j(&self, input: UploadRequest) {
        let _ = input;
    }

    #[route(path = "/k", methods = [POST])]
    #[upload(docs(colour = "red"))]
    async fn k(&self, input: UploadRequest) {
        let _ = input;
    }
}

fn main() {}
