use framework_core::prelude::*;

pub struct UserService;
pub struct RoleService;

#[route(path = "/items", methods = [GET], inject = [UserService, RoleService])]
async fn list(users: Arc<UserService>) -> Vec<i32> {
    let _ = users;
    Vec::new()
}

fn main() {}
