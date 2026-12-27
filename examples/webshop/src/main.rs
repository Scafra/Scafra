//! A shop with a basket, a checkout and pages for the staff.

mod basket;
mod catalog;
mod checkout;
mod letters;
mod orders;
mod pages;
mod payments;
mod settings;
mod staff;
#[cfg(test)]
mod tests;

#[scafra::main(layer = pages::for_people)]
async fn main() {}
