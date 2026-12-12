use framework_core::prelude::*;

pub trait Clock: Send + Sync {
    fn now(&self) -> u64;
}

#[derive(serde::Deserialize)]
pub struct Input {
    pub q: String,
}

#[derive(serde::Serialize)]
pub struct Output {
    pub q: String,
}

#[route(path = "/a/{org}/b/{id}", methods = [GET, POST, PUT, PATCH, DELETE], inject = [Clock])]
pub async fn everything(id: u32, input: Input, org: String, clock: Arc<dyn Clock>) -> Result<Output, AppError> {
    let _ = (id, org, clock.now());
    Ok(Output { q: input.q })
}

#[route(path = "/unit", methods = [DELETE])]
async fn unit() {}

#[route(path = "/created", methods = [POST], input = query)]
async fn created(input: Input) -> Created<Output> {
    Created(Output { q: input.q })
}

#[route(path = "/files/{*rest}", methods = [GET])]
async fn files(rest: String) -> Result<(), AppError> {
    let _ = rest;
    Ok(())
}

fn main() {
    let handlers = [everything_route(), unit_route(), created_route(), files_route()];
    assert_eq!(handlers[0].methods().len(), 5);
}
