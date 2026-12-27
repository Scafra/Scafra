//! Every error has a code that `scafra explain` knows.

/// Adds the code to an error that does not have one.
///
/// ```
/// let message = scafra_build::with_code("SCF0101", "nothing provides `Clock`");
/// assert!(message.ends_with("help: `scafra explain SCF0101` tells more"));
/// ```
pub fn with_code(code: &str, message: impl std::fmt::Display) -> String {
    let message = message.to_string();
    if message.contains("`scafra explain SCF") {
        message
    } else {
        format!("{message}\n  help: `scafra explain {code}` tells more")
    }
}
