use scafra::prelude::*;

#[derive(Default, serde::Deserialize, Config)]
#[config(section = "mail")]
struct Mail {
    host: String,
}

fn main() {}
