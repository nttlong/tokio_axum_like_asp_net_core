//! Invalid `#[route]` declarations must fail to compile with clear messages (AC12).
//! Regenerate expected output after an intentional message change with `TRYBUILD=overwrite`.

#[test]
fn route_macro_diagnostics() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
    t.pass("tests/ui/pass/*.rs");
}
