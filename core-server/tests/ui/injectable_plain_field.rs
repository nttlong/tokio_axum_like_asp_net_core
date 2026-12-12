use unvs::web::prelude::*;

#[injectable]
pub struct AuditService {
    context: Arc<RequestContextAccessor>,
    retries: u32,
}

fn main() {}
