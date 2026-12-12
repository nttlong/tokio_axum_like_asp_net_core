use unvs::web::prelude::*;

#[derive(serde::Deserialize)]
pub struct A {
    pub a: i32,
}

#[derive(serde::Deserialize)]
pub struct B {
    pub b: i32,
}

#[controller("/api")]
pub struct Items;

#[routes]
impl Items {
    #[route(path = "/items", methods = [POST])]
    async fn create(&self, a: A, b: B) -> i32 {
        a.a + b.b
    }
}

fn main() {}
