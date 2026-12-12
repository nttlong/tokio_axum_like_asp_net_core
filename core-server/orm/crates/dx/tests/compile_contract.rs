#[test]
fn invalid_models_and_queries_fail_at_build_time() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/*.rs");
}
