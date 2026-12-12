use framework_core::prelude::*;

#[route(path = "/items", methods = [GET, FETCH])]
async fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
