use framework_core::prelude::*;

#[route(path = "/items", methods = [GET, POST, GET])]
async fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
