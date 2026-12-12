use unvs::web::dto;
use serde::Serialize;

#[dto(inputs)]
pub struct A {
    pub name: String,
}

#[dto]
pub union B {
    pub a: u32,
}

#[dto(output)]
#[derive(Debug, Serialize)]
pub struct C {
    pub name: String,
}

#[dto]
pub fn d() {}

#[dto]
#[serde(crate = "serde")]
pub struct E {
    pub name: String,
}

fn main() {}
