use framework_core::prelude::*;

pub struct UserService;

#[route(path = "/items", methods = [GET], inject = [UserService, UserService])]
async fn list(users: Arc<UserService>) -> Vec<i32> {
    let _ = users;
    Vec::new()
}

fn main() {}
