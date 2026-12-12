use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET])]
    async fn list(&self, #[inject] count: u32) -> u32 {
        count
    }
}

fn main() {}
