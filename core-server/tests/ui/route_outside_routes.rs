use unvs::web::prelude::*;

#[route(path = "/items", methods = [GET])]
async fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
