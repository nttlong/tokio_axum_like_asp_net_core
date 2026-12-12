use unvs::web::prelude::*;

#[auth_policy]
#[controller("/x")]
struct Bearer;

fn main() {}
