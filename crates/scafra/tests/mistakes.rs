//! What a developer reads after the most frequent mistakes. A change of the
//! text shows up here, so that it is read before anybody else does.
//!
//! `TRYBUILD=overwrite cargo test -p scafra --all-features --test mistakes`
//! writes the new texts.

#[test]
fn mistakes_are_explained_where_they_are() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/mistakes/*.rs");
}
