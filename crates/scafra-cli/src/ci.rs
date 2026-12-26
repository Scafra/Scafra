//! `scafra new --ci` and `scafra add ci`: the checks of a project on a server.

use clap::ValueEnum;

/// Where the checks run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Ci {
    Github,
    Gitlab,
    None,
}

/// The database that the tests use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Database {
    Postgres,
    Mysql,
    /// None, or one in a file.
    None,
}

impl Ci {
    /// The file with its place in the project.
    pub(crate) fn file(self, database: Database) -> Option<(&'static str, String)> {
        match self {
            Self::Github => Some((
                ".github/workflows/ci.yml",
                include_str!("../templates/ci/github.yml").to_owned(),
            )),
            Self::Gitlab => Some((".gitlab-ci.yml", gitlab(database))),
            Self::None => None,
        }
    }
}

/// Jobs of GitLab cannot start containers without more rights, so the database
/// runs beside them.
fn gitlab(database: Database) -> String {
    let (services, variables) = match database {
        Database::Postgres => (
            "  services:\n    - postgres:18-alpine\n",
            "    POSTGRES_PASSWORD: only-for-tests\n    SCAFRA_TEST_DATABASE_URL: postgres://postgres:only-for-tests@postgres/postgres\n",
        ),
        Database::Mysql => (
            "  services:\n    - mysql:8.4\n",
            "    MYSQL_ROOT_PASSWORD: only-for-tests\n    SCAFRA_TEST_MYSQL_URL: mysql://root:only-for-tests@mysql/mysql\n",
        ),
        Database::None => ("", ""),
    };
    include_str!("../templates/ci/gitlab.yml")
        .replace("__DATABASE__", services)
        .replace("__VARIABLES__", variables)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitlab_has_the_database_beside_the_tests() {
        let (_, text) = Ci::Gitlab.file(Database::Postgres).unwrap();
        assert!(text.contains("  image: rust:1\n  services:\n    - postgres:"));
        assert!(text.contains("SCAFRA_TEST_DATABASE_URL"));
        let (_, text) = Ci::Gitlab.file(Database::None).unwrap();
        assert!(text.contains("  image: rust:1\n  variables:\n"));
        assert!(!text.contains("__"));
        assert!(Ci::None.file(Database::Mysql).is_none());
    }
}
