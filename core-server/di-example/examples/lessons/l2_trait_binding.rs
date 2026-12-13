use std::sync::Arc;
use unvs_commons::{GraphBuilder, bind, injectable, provide};

pub trait Mailer: Send + Sync {
    fn send(&self, to: &str, body: &str) -> String;
}

#[injectable(crate = unvs_commons)]
pub struct SmtpMailer;

impl Mailer for SmtpMailer {
    fn send(&self, to: &str, body: &str) -> String {
        format!("SMTP -> {to}: {body}")
    }
}

#[injectable(crate = unvs_commons)]
pub struct Signup {
    mailer: Arc<dyn Mailer>,
}

impl Signup {
    pub fn register(&self, email: &str) -> String {
        self.mailer.send(email, "welcome!")
    }
}

pub async fn run() {
    super::title("2. bind! trait -> implementation");

    let mut builder = GraphBuilder::new();
    provide!(builder, Signup, SmtpMailer);
    bind!(builder, dyn Mailer => SmtpMailer);

    let graph = builder.build().await.unwrap();
    println!("{}", graph.get::<Signup>().unwrap().register("an@example.com"));

    let by_trait = graph.get::<dyn Mailer>().unwrap();
    println!("resolve by trait: {}", by_trait.send("bob@example.com", "hi"));
}
