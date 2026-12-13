mod app_container;
mod controllers;
mod models;
mod repo;
mod server;
mod services;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    server::init::build()?.run_async().await?;
    Ok(())
}
