use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/upload", methods = [POST], body = chunked)]
    async fn upload(&self) {}
}

fn main() {}
