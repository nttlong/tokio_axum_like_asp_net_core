use unvs::web::prelude::*;

pub struct TenantData {
    pub tenant_id: i64,
}

pub struct OtherData;

#[controller("/a")]
struct TenantController;

#[routes]
impl TenantController {
    #[route(path = "/x", methods = [GET])]
    async fn x(&self, ctx: RequestContext<TenantData>) -> String {
        ctx.data().tenant_id.to_string()
    }
}

#[controller("/b")]
struct MixedController;

#[routes]
impl MixedController {
    #[route(path = "/x", methods = [GET])]
    async fn x(&self, ctx: RequestContext<TenantData>) -> String {
        ctx.data().tenant_id.to_string()
    }

    #[route(path = "/y", methods = [GET])]
    async fn y(&self, ctx: RequestContext<OtherData>) -> String {
        let _ = ctx;
        String::new()
    }
}

fn main() {
    let mut server = Server::<OtherData>::new("127.0.0.1", 0);
    server.add_controller::<TenantController>();
}
