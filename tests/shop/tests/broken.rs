//! Mistakes in SQL and in the use of modules stop the build, without a
//! database.

use std::{path::Path, process::Command};

fn check(features: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new(env!("CARGO"))
        .args([
            "check",
            "--offline",
            "--features",
            features,
            "--manifest-path",
        ])
        .arg(root.join("broken/Cargo.toml"))
        .env("CARGO_TARGET_DIR", root.join("../../target/broken"))
        .output()
        .unwrap();
    assert!(!output.status.success(), "the queries were accepted");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn a_wrong_column_is_named_with_its_place() {
    let errors = check("");
    for expected in [
        "table `orders` has no column `custmer`; did you mean `customer`?",
        "no table in this query has a column `totl`; did you mean `total`?",
        "src/main.rs:22",
    ] {
        assert!(errors.contains(expected), "{expected}:\n{errors}");
    }
}

#[test]
fn an_answer_without_a_column_that_the_type_reads_is_an_error() {
    let errors = check("answer");
    let expected = "the query does not return the column `orders`";
    assert!(errors.contains(expected), "{errors}");
    assert!(!errors.contains("another_schema"), "{errors}");
}

#[test]
fn the_inside_of_another_module_cannot_be_used() {
    let errors = check("inside");
    for expected in [
        "`crate::stock::shelf::FREE` at src/main.rs:",
        "is internal to the module `stock`",
        "SCF0130",
    ] {
        assert!(errors.contains(expected), "{expected}:\n{errors}");
    }
}
