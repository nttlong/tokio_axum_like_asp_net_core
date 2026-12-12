use unvs::web::prelude::*;

#[auth_policy]
enum Bearer {
    A,
}

fn main() {}
