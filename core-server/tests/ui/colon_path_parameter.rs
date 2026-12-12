use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/users/:id", methods = [GET])]
    async fn user(&self, id: i64) -> i64 {
        id
    }
}

fn main() {}
