use scafra::prelude::*;

pub struct NewSale {
    pub total: u64,
}

// [metrics]
#[derive(Labels)]
enum Channel {
    Shop,
    Web,
}

#[service]
pub struct Till {
    meter: Meter,
}

impl Till {
    #[timed] // a histogram for each function
    #[counted("sales.made")] // with the outcome `ok` or `error`
    pub async fn sell(&self, sale: NewSale, online: bool) -> Result<u64> {
        let amount = self
            .meter
            .counter::<Channel>("sales.amount", "What was sold.");
        amount.add(
            sale.total,
            if online { Channel::Web } else { Channel::Shop },
        );
        Ok(sale.total)
    }
}
// [/metrics]
