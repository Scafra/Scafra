//! Pages, mail and errors in the language of the reader.
//!
//! Each language is a file in the format [Fluent](https://projectfluent.org),
//! which knows how a language counts:
//!
//! ```ftl
//! # locales/en.ftl
//! basket = { $count ->
//!     [0] Your basket is empty
//!     [one] One thing in your basket
//!    *[other] { $count } things in your basket
//! }
//! error-order-closed = The order is closed
//!     .detail = It was sent on { $day }.
//! ```
//!
//! Name the files in a provider. They become a part of the program, and the
//! first one is for readers whose language is not there:
//!
//! ```ignore
//! #[provides]
//! pub fn languages() -> Result<Languages, LanguageError> {
//!     Languages::new([
//!         ("en", include_str!("../locales/en.ftl")),
//!         ("da", include_str!("../locales/da.ftl")),
//!     ])
//! }
//! ```
//!
//! The application does not start when a message is missing in one of them, so
//! no reader finds a hole.
//!
//! # Pages and answers
//!
//! Take [`Words`] as an argument of a route. A browser says in
//! `Accept-Language` what its user reads:
//!
//! ```ignore
//! #[get("/basket")]
//! async fn basket(words: Words, baskets: Arc<Baskets>) -> Result<View<BasketPage>> {
//!     let title = words.text("basket", [("count", 3)]);
//!     Ok(View(BasketPage { title, words }))
//! }
//! ```
//!
//! A template has them too: `{{ words.say("basket-title") }}`. Let a user choose
//! with a cookie: `languages.cookie: language`.
//!
//! # Mail and other work
//!
//! There is no browser then, so keep the language with the user:
//! `languages.words(&user.language).say("welcome")`.
//!
//! # Errors
//!
//! Nothing has to change in the code that fails. The answer is looked up by its
//! code, and `code` itself stays the same for programs:
//!
//! | Message | For |
//! |---|---|
//! | `error-order-closed` | `title` of the problem with the code `order_closed` |
//! | `.detail` of it | `detail` |
//! | `field-required`, `field-email` ... | the errors of `#[validate]`, also at the fields of a form |
//! | `field-range`, `-min`, `-max` | both limits, one of them; `{ $min }` and `{ $max }` |
//! | `field-length`, `-min`, `-max`, `-exact`, `-empty` | the same for the length of a text or a list |
//!
//! The common ones are already there in Danish, Dutch, English, French, German,
//! Norwegian, Spanish and Swedish. Write the same name in your own file to say
//! it in another way. What has no translation stays as it was written.
//!
//! | Setting | Meaning | Default |
//! |---|---|---|
//! | `languages.cookie` | a cookie with the choice of the user, before `Accept-Language` | none |

#![forbid(unsafe_code)]

mod common;
mod errors;
mod negotiate;
mod numbers;
pub mod routes;
pub mod words;

pub use routes::{languages, LanguageSettings, SpokenLanguages};
pub use words::{LanguageError, Languages, Value, Words};

scafra::module!();
