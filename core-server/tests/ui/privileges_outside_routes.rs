use unvs::web::prelude::*;

#[privileges(READ)]
async fn list() -> Vec<i32> {
    Vec::new()
}

fn main() {}
