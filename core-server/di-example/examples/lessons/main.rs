use unvs_commons::{GraphBuilder, injectable, provide};
mod l1_injectable;
mod l2_trait_binding;
mod l3_factory_and_instance;
mod l4_async_factory;
mod l5_factory_of;
mod l6_hooks;
mod l7_replace_for_tests;
mod l8_errors;
mod l9_container_scope;
mod l10_commons;
mod l11_app_container;
mod l12_wire;

fn title(name: &str) {
    println!("\n===== {name} =====");
}
#[injectable(crate = unvs_commons)]
struct AppContainer {

}

#[tokio::main]
async fn main() {
    l1_injectable::run().await;
    l2_trait_binding::run().await;
    l3_factory_and_instance::run().await;
    l4_async_factory::run().await;
    l5_factory_of::run().await;
    l6_hooks::run().await;
    l7_replace_for_tests::run().await;
    l8_errors::run().await;
    l9_container_scope::run();
    l10_commons::run().await;
    l11_app_container::run().await;
    l12_wire::run().await;
    

}
