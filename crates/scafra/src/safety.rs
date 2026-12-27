//! What a profile for production does not start with.

use crate::ScafraConfig;

/// Choices that are fine on a computer for development only. Each line names
/// the key.
#[allow(unused_mut, unused_variables)]
pub(crate) fn production_problems(config: &ScafraConfig) -> Vec<String> {
    let mut problems = Vec::new();
    #[cfg(feature = "bootui")]
    if config.bootui.enabled {
        problems.push("bootui.enabled: the Boot UI is for development".to_owned());
    }
    #[cfg(feature = "security")]
    if config.security.enabled {
        let security = &config.security;
        if security.session.enabled {
            if !security.session.secure {
                problems.push(
                    "security.session.secure: the cookie must only be sent over HTTPS".to_owned(),
                );
            }
            if config
                .server
                .cors
                .allowed_origins
                .iter()
                .any(|origin| origin == "*")
            {
                problems.push(
                    "server.cors.allowed_origins: name the sites instead of `*`, because logins are in cookies"
                        .to_owned(),
                );
            }
        }
        let secrets = [
            ("security.bearer_token", &security.bearer_token, 16),
            ("security.basic.password", &security.basic.password, 12),
            ("security.jwt.secret", &security.jwt.secret, 32),
        ];
        for (key, secret, least) in secrets {
            let Some(secret) = secret else { continue };
            if secret.len() < least {
                problems.push(format!("{key}: use at least {least} characters"));
            } else if is_placeholder(secret) {
                problems.push(format!("{key}: this looks like a value for development"));
            }
        }
    }
    problems
}

#[cfg(feature = "security")]
fn is_placeholder(secret: &str) -> bool {
    let secret = secret.to_lowercase();
    [
        "changeme",
        "change-me",
        "change_me",
        "password",
        "secret",
        "example",
        "only-for",
        "development",
        "insecure",
        "default",
    ]
    .iter()
    .any(|word| secret.contains(word))
        || secret
            .chars()
            .collect::<std::collections::HashSet<_>>()
            .len()
            < 5
}

#[cfg(all(test, feature = "security"))]
mod tests {
    use super::*;

    #[test]
    fn values_for_development_are_found() {
        let mut config = ScafraConfig::default();
        assert!(production_problems(&config).is_empty());
        config.security.enabled = true;
        config.security.session.enabled = true;
        config.security.session.secure = false;
        config.server.cors.allowed_origins = vec!["*".to_owned()];
        config.security.jwt.secret = Some("0123456789-this-is-my-secret-key-0123".to_owned());
        config.security.basic.password = Some("short".to_owned());
        config.security.bearer_token = Some("hT5-pq9_LwR2-Zx7vN".to_owned());
        let problems = production_problems(&config).join("\n");
        for key in [
            "session.secure",
            "cors.allowed_origins",
            "jwt.secret",
            "basic.password",
        ] {
            assert!(problems.contains(key), "{key} in {problems}");
        }
        assert!(!problems.contains("bearer_token"), "{problems}");
    }
}
