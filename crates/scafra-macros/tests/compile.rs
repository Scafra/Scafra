#[test]
fn macro_misuse_has_local_diagnostics() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/*.rs");
}

#[cfg(feature = "jobs")]
#[test]
fn schedules_are_checked_while_compiling() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui-jobs/*.rs");
}
