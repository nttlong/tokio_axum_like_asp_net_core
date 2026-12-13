use unvs::web::prelude::*;

#[dto(output)]
pub struct MeOutput {
    pub username: String,
}
