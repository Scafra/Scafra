//! Products that are kept for somebody.
//!
//! A network can lose an answer, so a caller has to be able to ask again. The
//! caller therefore chooses the id, and the same request twice is one
//! reservation. A released id stays in the table, because a slow copy of the
//! first request can arrive after the release.

use std::collections::BTreeMap;

use scafra::prelude::*;
use serde::{Deserialize, Serialize};

use crate::products::Products;

#[derive(Debug, Clone, Entity)]
#[entity(table = "reservations")]
pub struct Reservation {
    #[id(assigned)]
    pub id: String,
    pub total_cents: i64,
    pub released: bool,
}

#[derive(Debug, Clone, Entity)]
#[entity(table = "reserved_products")]
pub struct ReservedProduct {
    #[id]
    pub id: i64,
    pub reservation_id: String,
    pub product_id: i64,
    pub quantity: i64,
}

#[repository]
pub trait Reservations: Crud<Reservation, String> {
    #[query("update reservations set released = true where id = :id and released = false")]
    async fn release(&self, id: &str) -> Result<u64, DataError>;
}

#[repository]
pub trait ReservedProducts: Crud<ReservedProduct, i64> {
    #[query("select * from reserved_products where reservation_id = :id order by product_id")]
    async fn of(&self, id: &str) -> Result<Vec<ReservedProduct>, DataError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, Schema)]
pub struct Line {
    pub product_id: i64,
    #[validate(range(min = 1, max = 1000))]
    pub quantity: i64,
}

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct Wanted {
    #[validate(length(min = 1, max = 50), nested)]
    pub lines: Vec<Line>,
}

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Reserved {
    /// The price now. It does not change afterwards.
    pub total_cents: i64,
}

#[derive(Debug, Problem)]
pub enum ReservationError {
    #[problem(
        status = 409,
        code = "sold_out",
        detail = "There are not enough of a product."
    )]
    SoldOut,
    #[problem(
        status = 422,
        code = "unknown_product",
        detail = "A product does not exist."
    )]
    UnknownProduct,
    #[problem(
        status = 409,
        code = "id_used",
        detail = "The id belongs to another reservation."
    )]
    IdUsed,
    #[problem(
        status = 409,
        code = "released",
        detail = "The reservation was released."
    )]
    Released,
    #[problem(transparent)]
    Data(DataError),
}

impl From<DataError> for ReservationError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

#[service]
pub struct Warehouse {
    products: Arc<dyn Products>,
    reservations: Arc<dyn Reservations>,
    reserved: Arc<dyn ReservedProducts>,
}

impl Warehouse {
    /// Everything on the list is reserved, or nothing is.
    #[transactional]
    pub async fn reserve(&self, id: String, wanted: Wanted) -> Result<Reserved, ReservationError> {
        // The same product on two lines is one product.
        let mut quantities = BTreeMap::<i64, i64>::new();
        for line in &wanted.lines {
            *quantities.entry(line.product_id).or_default() += line.quantity;
        }
        if let Some(known) = self.reservations.find(&id).await? {
            return self.again(known, &quantities).await;
        }
        let ids = quantities.keys().copied().collect::<Vec<_>>();
        let products = self.products.find_many(&ids).await?;
        if products.len() != quantities.len() {
            return Err(ReservationError::UnknownProduct);
        }
        let total_cents = products
            .iter()
            .map(|product| product.price_cents * quantities[&product.id])
            .sum();
        let reservation = Reservation {
            id: id.clone(),
            total_cents,
            released: false,
        };
        self.reservations.insert(reservation).await?;
        for (product_id, quantity) in quantities {
            if self.products.take(product_id, quantity).await? == 0 {
                return Err(ReservationError::SoldOut);
            }
            let line = ReservedProduct {
                id: 0,
                reservation_id: id.clone(),
                product_id,
                quantity,
            };
            self.reserved.insert(line).await?;
        }
        Ok(Reserved { total_cents })
    }

    async fn again(
        &self,
        known: Reservation,
        quantities: &BTreeMap<i64, i64>,
    ) -> Result<Reserved, ReservationError> {
        if known.released {
            return Err(ReservationError::Released);
        }
        let lines = self.reserved.of(&known.id).await?;
        let same = lines
            .iter()
            .map(|line| (&line.product_id, &line.quantity))
            .eq(quantities);
        if !same {
            return Err(ReservationError::IdUsed);
        }
        let total_cents = known.total_cents;
        Ok(Reserved { total_cents })
    }

    /// Puts everything back. It can be asked for more than once.
    #[transactional]
    pub async fn release(&self, id: &str) -> Result<(), DataError> {
        if self.reservations.release(id).await? == 0 {
            return Ok(());
        }
        for line in self.reserved.of(id).await? {
            self.products
                .put_back(line.product_id, line.quantity)
                .await?;
        }
        Ok(())
    }
}

/// Reserves products under an id that the caller chooses.
#[authenticated]
#[put("/reservations/{id}")]
async fn reserve(
    warehouse: Arc<Warehouse>,
    Path(id): Path<String>,
    Valid(wanted): Valid<Json<Wanted>>,
) -> Result<Json<Reserved>, ReservationError> {
    Ok(Json(warehouse.reserve(id, wanted).await?))
}

/// Puts the products back.
#[authenticated]
#[delete("/reservations/{id}")]
async fn release(warehouse: Arc<Warehouse>, Path(id): Path<String>) -> Result<NoContent> {
    warehouse.release(&id).await?;
    Ok(NoContent)
}
