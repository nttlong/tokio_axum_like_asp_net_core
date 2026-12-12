use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [POST], status = 404)]
    async fn create(&self) -> i32 {
        1
    }
}

fn main() {}
