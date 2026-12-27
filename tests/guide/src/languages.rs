use scafra::prelude::*;
use scafra_languages::{LanguageError, Languages, Words};

#[service]
pub struct Baskets;

impl Baskets {
    async fn size(&self) -> Result<i64> {
        Ok(2)
    }
}

// [basket]
#[provides]
pub fn languages() -> Result<Languages, LanguageError> {
    Languages::new([("en", include_str!("../locales/en.ftl"))])
}

#[get("/basket")]
async fn basket(words: Words, baskets: Arc<Baskets>) -> Result<String> {
    Ok(words.text("basket", [("count", baskets.size().await?)]))
}
// [/basket]
