//! Messages for the errors of the framework itself.

/// What every other language is compared with.
pub(crate) const ENGLISH: &str = include_str!("common/en.ftl");

/// Languages whose errors need no work from an application.
pub(crate) const ALL: [(&str, &str); 8] = [
    ("en", ENGLISH),
    ("da", include_str!("common/da.ftl")),
    ("de", include_str!("common/de.ftl")),
    ("es", include_str!("common/es.ftl")),
    ("fr", include_str!("common/fr.ftl")),
    ("nb", include_str!("common/nb.ftl")),
    ("nl", include_str!("common/nl.ftl")),
    ("sv", include_str!("common/sv.ftl")),
];
