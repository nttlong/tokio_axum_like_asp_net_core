use unvs::web::prelude::*;

#[controller("/users")]
struct Users;

#[routes]
impl Users {
    #[route(path = "/", methods = [GET])]
    #[public]
    #[privileges(READ)]
    async fn list(&self) -> &'static str {
        "ok"
    }
}

fn main() {}
