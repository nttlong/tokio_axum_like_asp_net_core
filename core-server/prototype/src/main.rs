
mod server;
use matchit::Router;
use std::io;
use std::sync::Arc;


use may_minihttp::{HttpServer, HttpService, Request, Response};

type Handler = fn(&str) -> String;

#[derive(Clone)]
struct App {
    router: Arc<Router<Handler>>,
}

// Handlers

fn say_hello(name: &str) -> String {
    format!("Hello {}", name)
}

fn say_goodbye(name: &str) -> String {
    format!("Goodbye {}", name)
}

// HTTP Service

impl HttpService for App {
    fn call(
        &mut self,
        req: Request,
        res: &mut Response,
    ) -> io::Result<()> {

        let path = req.path().split('?').next().unwrap_or("/");

        match self.router.at(path) {
            Ok(matched) => {
                let name = matched.params.get("name").unwrap_or("");

                let handler = matched.value;
                let body_name    = handler(name);
                res.body(body_name.as_str());
            }
            Err(_) => {
                res.status_code(404, "Not Found");
                res.body("Route not found");
            }
        }

        Ok(())
    }
}

fn main() {
    let mut router: Router<Handler> = Router::new();

    // Register routes

    router.insert("/hello/{name}", say_hello).unwrap();

    router.insert("/goodbye/{name}", say_goodbye).unwrap();

    let app = App {
        router: Arc::new(router),
    };

    println!("HTTP Server listening on port 8080");

    HttpServer(app)
        .start("0.0.0.0:8080")
        .unwrap()
        .join()
        .unwrap();
}