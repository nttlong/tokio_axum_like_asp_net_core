use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET], format = json)]
    async fn list(&self) -> Vec<i32> {
        Vec::new()
    }
}

fn main() {}
