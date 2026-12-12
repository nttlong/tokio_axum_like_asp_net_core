use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET])]
    async fn list(&self) -> Vec<i32> {
        Vec::new()
    }

    #[route(path = "/items", methods = [POST, GET])]
    async fn other(&self) -> Vec<i32> {
        Vec::new()
    }
}

fn main() {}
