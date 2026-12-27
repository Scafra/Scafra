mod components;
#[cfg(feature = "gift-cards")]
mod gift_cards;
mod payments;
mod resources;
mod routes;

#[scafra::main]
async fn main() {}

#[cfg(test)]
mod tests;
