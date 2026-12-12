use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET], content_type = "json")]
    async fn list(&self) -> String {
        String::new()
    }
}

fn main() {}
