#[test]
fn readme_examples_are_the_compiled_examples() {
    let readme =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/readme.md"))
            .unwrap()
            .replace("\r\n", "\n");
    let blocks: Vec<&str> = readme
        .split("```rust\n")
        .skip(1)
        .map(|rest| &rest[..rest.find("```").unwrap()])
        .collect();
    let examples = [
        include_str!("../examples/readme_hello.rs"),
        include_str!("../examples/readme_products.rs"),
        include_str!("../examples/readme_files.rs"),
        include_str!("../examples/readme_auth.rs"),
    ];
    assert_eq!(blocks.len(), examples.len());
    for (block, example) in blocks.iter().zip(examples) {
        assert_eq!(*block, example.replace("\r\n", "\n"));
    }
}

#[test]
fn the_shipped_configuration_parses_and_builds() {
    let path = format!("{}/application.yaml", env!("CARGO_MANIFEST_DIR"));
    let config = unvs::web::ConfigLoader::new()
        .file(&path)
        .env_vars([("DATA_DIR", "data")])
        .load()
        .expect("application.yaml");
    let settings = example_app::security::DemoAuthSettings::from_config(&config).expect("auth");
    assert_eq!(settings.tokens.len(), 2);
    assert!(settings.roles.contains_key("admin"));
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let app = runtime
        .block_on(example_app::build_server("127.0.0.1", 0, config).build())
        .expect("the shipped configuration builds");
    assert!(!app.endpoints().is_empty());
}
