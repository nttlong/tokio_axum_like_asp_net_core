mod controllers;
mod server;

use unvs::web::prelude::*;

#[dto(input)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
pub struct HelloOutput {
    pub message: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    server::init::build().run_async().await?;
    Ok(())
}
