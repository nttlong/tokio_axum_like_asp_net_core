use framework_core::prelude::*;

#[route(path = "/items", methods = [GET])]
fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
