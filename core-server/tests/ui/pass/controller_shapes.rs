use unvs::web::prelude::*;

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

#[controller("/a")]
pub struct Everything {
    clock: Arc<dyn Clock>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl Everything {
    #[route(path = "/{org}/b/{id}", methods = [GET, POST, PUT, PATCH, DELETE])]
    pub async fn everything(&self, id: u32, input: Input, org: String) -> Result<Output, AppError> {
        let _ = (id, org, self.clock.now());
        Ok(Output { q: input.q })
    }

    #[route(path = "/unit", methods = [DELETE])]
    async fn unit(&self) {}

    #[route(path = "/created", methods = [POST], input = query)]
    async fn created(&self, input: Input) -> Created<Output> {
        Created(Output { q: input.q })
    }

    #[route(path = "/accepted", methods = [POST], status = 202, input = json)]
    async fn accepted(&self, input: Input) -> Output {
        Output { q: input.q }
    }

    #[route(path = "/files/{*rest}", methods = [GET])]
    async fn files(&self, rest: String) -> Result<(), AppError> {
        let _ = rest;
        Ok(())
    }

    #[route(path = "/text", methods = [GET], content_type = "text/plain; charset=utf-8")]
    async fn text(&self) -> String {
        "hi".to_owned()
    }

    #[route(path = "/upload/{id}", methods = [PUT], body = stream)]
    async fn upload(&self, id: u32) -> Result<String, AppError> {
        let mut stream = self.context.current()?.take_body_stream()?;
        let mut total = 0usize;
        while let Some(chunk) = stream.next_chunk().await? {
            total += chunk.len();
        }
        Ok(format!("{id}:{total}"))
    }

    pub fn helper(&self) -> u64 {
        self.clock.now()
    }
}

fn main() {
    let _ = <Everything as Controller>::PREFIX;
    let _ = <Everything as Injectable>::dependencies();
}
