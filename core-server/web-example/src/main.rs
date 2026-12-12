use unvs::web::prelude::*;

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[controller("/api")]
pub struct HelloController;

#[routes]
impl HelloController {
    #[route(path = "/hello", methods = [GET])]
    pub async fn hello(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: format!("Hello {}", input.name),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("127.0.0.1", 8080);
    server.add_controller::<HelloController>();
    println!("listening on http://127.0.0.1:8080/api/hello?name=world");
    server.run_async().await?;
    Ok(())
}
