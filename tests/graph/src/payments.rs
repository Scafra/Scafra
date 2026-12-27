use scafra::prelude::*;

pub trait PaymentMethod: Send + Sync {
    fn name(&self) -> &'static str;
}

macro_rules! method {
    ($type:ident, $name:literal) => {
        impl PaymentMethod for $type {
            fn name(&self) -> &'static str {
                $name
            }
        }
    };
}

#[service(order = 20)]
#[allow(dead_code, reason = "the graph leaves it out")]
pub struct Invoice;
method!(Invoice, "invoice");
#[service(order = 10)]
pub struct Card;
#[service(order = 15)]
#[cfg(feature = "loyalty")]
pub struct Points;
#[service(order = 1, when = "payments.cash")]
pub struct Cash;

// The graph reads implementations from the source, not from macros.
impl PaymentMethod for Card {
    fn name(&self) -> &'static str {
        "card"
    }
}
#[cfg(feature = "loyalty")]
impl PaymentMethod for Points {
    fn name(&self) -> &'static str {
        "points"
    }
}
impl PaymentMethod for Cash {
    fn name(&self) -> &'static str {
        "cash"
    }
}

#[service]
pub struct Checkout {
    methods: Vec<Arc<dyn PaymentMethod>>,
}

impl Checkout {
    pub fn methods(&self) -> Vec<&'static str> {
        self.methods.iter().map(|method| method.name()).collect()
    }
}
