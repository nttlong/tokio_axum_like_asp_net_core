use framework_core::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct HelloInput {
    pub name: String,
}

#[derive(Serialize)]
pub struct HelloOutput {
    pub message: String,
}

#[injectable]
pub struct GreetService;

impl GreetService {
    pub fn greet(&self, name: &str) -> String {
        format!("Hello, {name}!")
    }
}

#[controller("/api")]
pub struct HelloController {
    greet: Arc<GreetService>,
}

#[routes]
impl HelloController {
    #[route(path = "/", methods = [GET])]
    pub async fn hello_world(&self) -> HelloOutput {
        HelloOutput {
            message: "Hello, world!".to_string(),
        }
    }

    #[route(path = "/hello", methods = [GET, POST])]
    pub async fn hello(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: self.greet.greet(&input.name),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut server = Server::new("127.0.0.1", 3000);
    provide!(server, GreetService);
    server.add_controller::<HelloController>();
    println!("listening on http://127.0.0.1:3000/api");
    server.run()?;
    Ok(())
}
