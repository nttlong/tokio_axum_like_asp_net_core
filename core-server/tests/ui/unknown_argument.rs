use framework_core::prelude::*;

#[route(path = "/items", methods = [GET], body = json)]
async fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
