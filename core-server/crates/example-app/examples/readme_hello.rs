use unvs::web::prelude::*;

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[injectable]
pub struct GreetService;

impl GreetService {
    pub fn greet(&self, name: &str) -> String {
        format!("Hello {name}")
    }
}

#[controller("/api/users")]
pub struct UserController {
    greet: Arc<GreetService>,
    context: Arc<RequestContextAccessor>,
}

#[routes]
impl UserController {
    #[route(path = "/hello", methods = [GET, POST])]
    pub async fn hello(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: self.greet.greet(&input.name),
        }
    }

    #[route(path = "/url", methods = [GET])]
    pub async fn url(&self) -> Result<UrlOutput, AppError> {
        let ctx = self.context.current()?;
        Ok(UrlOutput {
            url: ctx.relative_url().to_owned(),
        })
    }
}

#[dto(output)]
pub struct UrlOutput {
    pub url: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("0.0.0.0", 8080);
    server.load_config("application.yaml")?;
    provide!(server, GreetService);
    server.add_controller::<UserController>();
    server.run_async().await?;
    Ok(())
}
