use scafra::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, Config)]
#[config(prefix = "shop")]
#[serde(default)]
pub struct Shop {
    name: String,
    limit: u32,
    password: Option<Secret>,
}

#[get("/")]
async fn show(shop: Settings<Shop>) -> String {
    let password = shop
        .password
        .as_ref()
        .map(|password| password.expose().to_owned());
    format!(
        "{} {} {}",
        shop.name,
        shop.limit,
        password.unwrap_or_default()
    )
}

scafra::config_section!("other");

#[scafra::main]
async fn main() {}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;

    #[scafra::test]
    async fn settings_are_as_the_script_says(app: TestApp) {
        let expected = std::env::var("EXPECTED");
        let expected = expected.unwrap_or_else(|_| "from the file 1 ".to_owned());
        assert_eq!(app.get("/").await.text(), expected);
    }
}
