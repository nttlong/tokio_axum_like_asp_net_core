use unvs::web::prelude::*;

pub trait Listing {
    fn list(&self) -> Vec<i32>;
}

#[controller("/api")]
pub struct Items;

#[routes]
impl Listing for Items {
    fn list(&self) -> Vec<i32> {
        Vec::new()
    }
}

fn main() {}
