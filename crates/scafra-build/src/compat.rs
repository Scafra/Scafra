//! Which versions of Scafra a library fits.

use semver::{Prerelease, Version, VersionReq};

pub(crate) const SCAFRA: &str = env!("CARGO_PKG_VERSION");

fn failure(message: impl std::fmt::Display) -> String {
    crate::with_code("SCF0112", message.to_string())
}

/// `2.1.0-beta.1` counts as `2.1.0`. Otherwise no library could be tried with a
/// version before it is released.
fn release(version: &str) -> Result<Version, String> {
    let mut version = Version::parse(version)
        .map_err(|error| failure(format_args!("`{version}` is not a version: {error}")))?;
    version.pre = Prerelease::EMPTY;
    Ok(version)
}

fn fits(requirement: &str, scafra: &str) -> Result<bool, String> {
    let requirement = VersionReq::parse(requirement).map_err(|error| {
        failure(format_args!(
            "`{requirement}` does not say which versions of Scafra fit, as in `>=2.1, <3`: {error}"
        ))
    })?;
    Ok(requirement.matches(&release(scafra)?))
}

/// While the library itself is built.
pub(crate) fn check_library(requirement: &str) -> Result<(), String> {
    if fits(requirement, SCAFRA)? {
        return Ok(());
    }
    Err(failure(format_args!(
        "this library says that it fits Scafra {requirement}, and is built with Scafra {SCAFRA}; change \
         `scafra` in its Cargo.toml, or the versions in `scafra::module!(scafra = \"...\")`"
    )))
}

/// While the application is built. `scafra` is the version that it uses.
pub(crate) fn check_application(
    name: &str,
    version: &str,
    requirement: &str,
    built_with: &str,
    scafra: &str,
) -> Result<(), String> {
    if !requirement.is_empty() {
        if !fits(requirement, scafra)? {
            return Err(failure(format_args!(
                "`{name}` {version} fits Scafra {requirement}, and this application uses Scafra {scafra}; choose \
                 another version of `{name}`, or of `scafra`, in Cargo.toml"
            )));
        }
        return Ok(());
    }
    let (library, application) = (release(built_with)?, release(scafra)?);
    let same = library.major == application.major
        && (library.major != 0 || library.minor == application.minor);
    if same {
        return Ok(());
    }
    Err(failure(format_args!(
        "`{name}` {version} is built with Scafra {built_with}, and this application uses Scafra {scafra}; choose a \
         version of `{name}` for the same Scafra"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_before_the_release_counts_as_the_release() {
        assert_eq!(fits(">=2.1, <3", "2.1.0-beta.1"), Ok(true));
        assert_eq!(fits(">=2.1, <3", "2.0.7"), Ok(false));
        assert_eq!(fits(">=2.1, <3", "3.0.0-alpha.1"), Ok(false));
        assert!(fits("two", "2.0.0").unwrap_err().contains(">=2.1, <3"));
    }

    #[test]
    fn the_application_is_told_what_to_change() {
        let error =
            check_application("mail_kit", "1.2.0", ">=2.1, <3", "2.1.0", "2.0.0").unwrap_err();
        assert!(
            error.contains("`mail_kit` 1.2.0 fits Scafra >=2.1, <3"),
            "{error}"
        );
        assert!(error.contains("uses Scafra 2.0.0"), "{error}");
        assert_eq!(
            check_application("a", "1.0.0", "", "2.4.0", "2.0.0"),
            Ok(())
        );
        let error = check_application("a", "1.0.0", "", "3.0.0", "2.0.0").unwrap_err();
        assert!(error.contains("built with Scafra 3.0.0"), "{error}");
    }
}
