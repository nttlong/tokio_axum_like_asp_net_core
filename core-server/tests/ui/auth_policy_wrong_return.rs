use unvs::web::prelude::*;

#[auth_policy]
struct Bearer;

impl Bearer {
    async fn authenticate(&self, _: &RequestContext) -> Result<String, AppError> {
        Ok(String::new())
    }
}

fn main() {}
