use unvs::web::dto;

pub struct Plain {
    pub value: u32,
}

#[dto(output)]
pub struct Output {
    pub plain: Plain,
}

fn main() {}
