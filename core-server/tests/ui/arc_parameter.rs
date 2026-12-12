use unvs::web::prelude::*;

pub struct Clock(pub u64);

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [GET])]
    async fn list(&self, clock: Arc<Clock>) -> u64 {
        clock.0
    }
}

fn main() {}
