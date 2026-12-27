//! When and from which commit an application is built.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Shown by `/info`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BuildInfo {
    pub(crate) commit: Option<String>,
    pub(crate) time: String,
    /// Files that change with the commit.
    pub(crate) files: Vec<PathBuf>,
}

impl BuildInfo {
    /// `SCAFRA_BUILD_COMMIT` is for builds without a `.git` directory, for
    /// example in a container. `SOURCE_DATE_EPOCH` makes builds repeatable.
    pub(crate) fn read(manifest_dir: &Path) -> Self {
        let seconds = env::var("SOURCE_DATE_EPOCH")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            });
        let (commit, files) = match env::var("SCAFRA_BUILD_COMMIT") {
            Ok(commit) if !commit.is_empty() => (Some(commit), Vec::new()),
            _ => git_commit(manifest_dir).unwrap_or_default(),
        };
        Self {
            commit,
            time: rfc3339(seconds),
            files,
        }
    }
}

/// Reads the files of git, so the program is not needed.
fn git_commit(manifest_dir: &Path) -> Option<(Option<String>, Vec<PathBuf>)> {
    let git = manifest_dir.ancestors().find_map(|directory| {
        let git = directory.join(".git");
        if git.is_dir() {
            return Some(git);
        }
        // A work tree or a submodule has a file that names the directory.
        let text = fs::read_to_string(&git).ok()?;
        Some(directory.join(text.strip_prefix("gitdir:")?.trim()))
    })?;
    let head = git.join("HEAD");
    let text = fs::read_to_string(&head).ok()?;
    let mut files = vec![head];
    let commit = match text.trim().strip_prefix("ref: ") {
        None => Some(text.trim().to_owned()),
        Some(name) => {
            // Work trees share the branches of the main one.
            let common = fs::read_to_string(git.join("commondir"))
                .map(|directory| git.join(directory.trim()))
                .unwrap_or(git);
            let branch = common.join(name);
            match fs::read_to_string(&branch) {
                Ok(commit) => {
                    files.push(branch);
                    Some(commit.trim().to_owned())
                }
                Err(_) => {
                    let packed = common.join("packed-refs");
                    let text = fs::read_to_string(&packed).ok()?;
                    files.push(packed);
                    text.lines()
                        .filter_map(|line| line.split_once(' '))
                        .find(|(_, known)| *known == name)
                        .map(|(commit, _)| commit.to_owned())
                }
            }
        }
    };
    // It ends up in the program, so it must be what it claims to be.
    let commit = commit.filter(|commit| commit.bytes().all(|byte| byte.is_ascii_hexdigit()));
    Some((commit, files))
}

fn rfc3339(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days since 1 March of year 0, in cycles of 400 years.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_as_utc() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_735_689_599, "2024-12-31T23:59:59Z"),
            (1_798_131_661, "2026-12-24T17:01:01Z"),
        ] {
            assert_eq!(rfc3339(seconds), text);
        }
    }

    #[test]
    fn the_commit_is_read_from_a_branch_and_from_packed_branches() {
        let root = env::temp_dir().join(format!("scafra-build-info-{}", std::process::id()));
        let git = root.join(".git");
        fs::create_dir_all(git.join("refs/heads")).unwrap();
        fs::create_dir_all(root.join("app")).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(git.join("packed-refs"), "# pack\nabc1 refs/heads/main\n").unwrap();
        let commit = || git_commit(&root.join("app")).unwrap().0;
        assert_eq!(commit().as_deref(), Some("abc1"));
        fs::write(git.join("refs/heads/main"), "abc2\n").unwrap();
        assert_eq!(commit().as_deref(), Some("abc2"));
        fs::write(git.join("refs/heads/main"), "not a commit\n").unwrap();
        assert_eq!(commit(), None);
        fs::remove_dir_all(root).unwrap();
    }
}
