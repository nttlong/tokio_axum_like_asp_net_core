use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET])]
    async fn list(&mut self) -> Vec<i32> {
        Vec::new()
    }
}

fn main() {}
