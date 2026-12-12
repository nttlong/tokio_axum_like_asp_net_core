use unvs::web::prelude::*;

#[derive(serde::Deserialize)]
pub struct Upload {
    pub name: String,
}

#[controller("/api")]
pub struct Files;

#[routes]
impl Files {
    #[route(path = "/upload", methods = [POST], body = stream)]
    async fn upload(&self, input: Upload) -> String {
        input.name
    }
}

fn main() {}
