use scafra::prelude::*;

#[derive(Entity)]
#[entity(table = "orders")]
pub struct Order {
    #[id]
    pub id: i64,
    #[cfg(not(feature = "answer"))]
    pub custmer: String,
    pub total: i64,
}

#[derive(Row)]
pub struct Customer {
    pub customer: String,
    pub orders: i64,
}

#[cfg(not(feature = "answer"))]
#[repository]
pub trait Orders: Crud<Order, i64> {
    #[query("select id from orders where totl > :least")]
    async fn large(&self, least: i64) -> Result<Vec<i64>, DataError>;
}

/// The columns exist, but the answer has no `orders`.
#[cfg(feature = "answer")]
#[repository]
pub trait Customers {
    #[query("select customer, count(*) from orders group by customer")]
    async fn customers(&self) -> Result<Vec<Customer>, DataError>;

    #[query(unchecked, "select customer, 1 as orders from another_schema")]
    async fn trusted(&self) -> Result<Vec<Customer>, DataError>;
}

#[cfg(feature = "inside")]
mod stock {
    scafra::boundary!();

    pub mod shelf {
        pub const FREE: u32 = 1;
    }
}

/// Only what `stock` declares itself is for other modules.
#[cfg(feature = "inside")]
#[get("/free")]
async fn free() -> Json<u32> {
    Json(stock::shelf::FREE)
}

/// Only `Note` has a key that nothing fills.
#[cfg(feature = "key")]
mod keys {
    use scafra::{data::sqlx::types::Uuid, prelude::*};

    #[derive(Entity)]
    #[entity(table = "notes")]
    pub struct Note {
        #[id]
        pub id: Uuid,
        pub body: String,
    }

    #[derive(Entity)]
    #[entity(table = "notes")]
    pub struct AssignedNote {
        #[id(assigned)]
        pub id: Uuid,
        pub body: String,
    }

    #[derive(Entity)]
    #[entity(table = "notes", unchecked)]
    pub struct UncheckedNote {
        #[id]
        pub id: Uuid,
        pub body: String,
    }

    #[derive(Entity)]
    #[entity(table = "drafts")]
    pub struct Draft {
        #[id]
        pub id: Uuid,
    }

    #[derive(Entity)]
    #[entity(table = "stamped")]
    pub struct Stamped {
        #[id]
        pub id: Option<Uuid>,
    }

    #[derive(Entity)]
    #[entity(table = "counters")]
    pub struct Counter {
        #[id]
        pub id: i64,
    }
}

#[scafra::main]
async fn main() {}
