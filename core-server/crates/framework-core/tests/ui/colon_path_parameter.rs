use framework_core::prelude::*;

#[route(path = "/users/:id", methods = [GET])]
async fn user(id: i64) -> i64 {
    id
}

fn main() {}
