use unvs::web::prelude::*;

#[injectable]
pub struct Repository<T: Send + Sync + 'static> {
    inner: Arc<T>,
}

fn main() {}
