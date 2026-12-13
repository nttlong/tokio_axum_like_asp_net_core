#![allow(dead_code)]

use std::sync::Arc;
use unvs_commons::{BoxError, DiError, GraphBuilder, injectable, provide};

pub struct NotRegistered;

#[injectable(crate = unvs_commons)]
pub struct NeedsMissing {
    missing: Arc<NotRegistered>,
}

#[injectable(crate = unvs_commons)]
pub struct Egg {
    chicken: Arc<Chicken>,
}

#[injectable(crate = unvs_commons)]
pub struct Chicken {
    egg: Arc<Egg>,
}

#[injectable(crate = unvs_commons)]
pub struct Alone;

pub async fn run() {
    super::title("8. errors are found at startup");

    let mut missing = GraphBuilder::new();
    provide!(missing, NeedsMissing);
    show(missing.validate().unwrap_err());

    let mut cycle = GraphBuilder::new();
    provide!(cycle, Egg, Chicken);
    show(cycle.validate().unwrap_err());

    let mut duplicate = GraphBuilder::new();
    provide!(duplicate, Alone, Alone);
    show(duplicate.validate().unwrap_err());

    let mut failing = GraphBuilder::new();
    failing.factory::<String, (), BoxError>(|()| Err("cannot read config file".into()));
    show(failing.build().await.unwrap_err());

    let graph = GraphBuilder::new().build().await.unwrap();
    show(graph.get::<Alone>().err().unwrap());
}

fn show(error: DiError) {
    let kind = match &error {
        DiError::Missing { .. } => "Missing",
        DiError::Cycle { .. } => "Cycle",
        DiError::Duplicate { .. } => "Duplicate",
        DiError::ProviderFailed { .. } => "ProviderFailed",
        DiError::NotRegistered { .. } => "NotRegistered",
        _ => "Other",
    };
    println!("{kind:>14}: {error}");
}
