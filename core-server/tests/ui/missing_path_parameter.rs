use unvs::web::prelude::*;

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/users/{id}/posts/{post_id}", methods = [GET])]
    async fn post(&self, id: i64) -> i64 {
        id
    }
}

fn main() {}
