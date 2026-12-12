use framework_core::prelude::*;

pub struct UserService;

#[route(path = "/items", methods = [GET])]
async fn list(users: Arc<UserService>) -> Vec<i32> {
    let _ = users;
    Vec::new()
}

fn main() {}
