//! What a person wants to buy. It is in the session, so nobody has to sign in.
//!
//! Only the products and the numbers are kept. Names and prices are read each
//! time, so an old basket never has an old price.

use askama::Template;
use scafra::{prelude::*, web::axum::response::Redirect};
use scafra_session::Session;
use scafra_views::{Submitted, View};
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Product, Products},
    pages::{Frame, Message},
    settings::{kroner, ShopSettings},
};

const BASKET: &str = "basket";
const MOST: i64 = 20;
/// A session is read for each request, so it must stay small.
const MOST_PRODUCTS: usize = 50;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Basket(Vec<(i64, i64)>);

impl Basket {
    pub fn of(session: &Session) -> Self {
        session.get(BASKET).unwrap_or_default()
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        Ok(session.insert(BASKET, self)?)
    }

    pub fn empty(session: &Session) {
        session.remove(BASKET);
    }

    pub fn count(&self) -> i64 {
        self.0.iter().map(|(_, quantity)| quantity).sum()
    }

    fn quantity(&self, product: i64) -> i64 {
        let line = self.0.iter().find(|(id, _)| *id == product);
        line.map_or(0, |(_, quantity)| *quantity)
    }

    fn set(&mut self, product: i64, quantity: i64) {
        let quantity = quantity.min(MOST);
        if quantity < 1 {
            self.0.retain(|(id, _)| *id != product);
        } else if let Some(line) = self.0.iter_mut().find(|(id, _)| *id == product) {
            line.1 = quantity;
        } else if self.0.len() < MOST_PRODUCTS {
            self.0.push((product, quantity));
        }
    }
}

pub struct Line {
    pub product: Product,
    pub quantity: i64,
}

impl Line {
    pub fn cents(&self) -> i64 {
        self.product.price_cents * self.quantity
    }

    pub fn price(&self) -> String {
        kroner(self.cents())
    }

    pub fn is_missing(&self) -> bool {
        self.product.stock < self.quantity
    }
}

/// The basket with the prices of this moment.
pub struct Bill {
    pub lines: Vec<Line>,
    pub delivery_cents: i64,
    pub total_cents: i64,
}

impl Bill {
    pub fn delivery(&self) -> String {
        match self.delivery_cents {
            0 => "Free".to_owned(),
            cents => kroner(cents),
        }
    }

    pub fn total(&self) -> String {
        kroner(self.total_cents)
    }

    /// The part of the total that is VAT, at 25 %.
    pub fn vat(&self) -> String {
        kroner(self.total_cents / 5)
    }

    pub fn can_be_bought(&self) -> bool {
        !self.lines.is_empty() && !self.lines.iter().any(Line::is_missing)
    }
}

#[service]
pub struct Till {
    products: Arc<dyn Products>,
    settings: Settings<ShopSettings>,
}

impl Till {
    /// Leaves out what is not for sale any more.
    pub async fn bill(&self, basket: &Basket) -> Result<Bill, DataError> {
        let ids = basket.0.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let mut found = self.products.find_many(&ids).await?;
        found.retain(|product| product.visible);
        found.sort_by_key(|product| ids.iter().position(|id| *id == product.id));
        let lines = found
            .into_iter()
            .map(|product| Line {
                quantity: basket.quantity(product.id),
                product,
            })
            .collect::<Vec<_>>();
        let products_cents = lines.iter().map(Line::cents).sum();
        let delivery_cents = self.settings.delivery(products_cents);
        Ok(Bill {
            lines,
            delivery_cents,
            total_cents: products_cents + delivery_cents,
        })
    }
}

#[derive(Template)]
#[template(path = "basket.html")]
struct BasketPage {
    frame: Frame,
    bill: Bill,
}

#[get("/basket")]
#[public]
async fn show(frame: Frame, session: Session, till: Arc<Till>) -> Result<View<BasketPage>> {
    let bill = till.bill(&Basket::of(&session)).await?;
    Ok(View(BasketPage { frame, bill }))
}

#[derive(Deserialize, Validate)]
struct Quantity {
    #[validate(range(min = 0, max = 20))]
    quantity: i64,
}

fn quantity(form: Submitted<Quantity>) -> Result<i64> {
    let given = form.accept().map_err(|_| {
        // The page offers nothing else, so this was not written by our form.
        AppError::public_validation("the quantity must be from 0 to 20")
    })?;
    Ok(given.quantity)
}

/// Puts more of a product in the basket.
#[post("/basket/{product}/add")]
#[public]
async fn add(
    session: Session,
    products: Arc<dyn Products>,
    Path(product): Path<i64>,
    form: Submitted<Quantity>,
) -> Result<Redirect> {
    let quantity = quantity(form)?;
    let product = products.get(&product).await?;
    if !product.visible {
        return Err(AppError::NotFound);
    }
    let mut basket = Basket::of(&session);
    basket.set(product.id, basket.quantity(product.id) + quantity);
    basket.save(&session)?;
    Message::tell(&session, &format!("{} is in your basket.", product.name))?;
    Ok(Redirect::to("/basket"))
}

/// Changes how many. None takes it out.
#[post("/basket/{product}")]
#[public]
async fn change(
    session: Session,
    Path(product): Path<i64>,
    form: Submitted<Quantity>,
) -> Result<Redirect> {
    let quantity = quantity(form)?;
    let mut basket = Basket::of(&session);
    basket.set(product, quantity);
    basket.save(&session)?;
    Ok(Redirect::to("/basket"))
}
