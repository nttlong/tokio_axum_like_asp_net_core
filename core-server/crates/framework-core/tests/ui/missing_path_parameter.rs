use framework_core::prelude::*;

#[route(path = "/users/{id}/posts/{post_id}", methods = [GET])]
async fn post(id: i64) -> i64 {
    id
}

fn main() {}
