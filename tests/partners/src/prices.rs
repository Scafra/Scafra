//! The same protection without HTTP.

use std::sync::atomic::{AtomicU32, Ordering};

use scafra::{prelude::*, resilience::Rejected};

#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    #[error("the file is locked")]
    Locked,
    #[error("there is no price")]
    Unknown,
    // `"{0}"` keeps it among the sources.
    #[error("{0}")]
    Rejected(#[from] Rejected),
}

impl PriceError {
    fn is_temporary(&self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

#[service]
pub struct Prices {
    #[state]
    reads: AtomicU32,
}

impl Prices {
    /// Works on the third attempt for `pen`, and never for `ink`.
    #[retry(attempts = 3, delay = "1ms", when = PriceError::is_temporary)]
    #[fallback(last_known)]
    #[circuit_breaker(failures = 6, open = "30s")]
    #[concurrency(20)]
    pub async fn price(&self, item: String) -> Result<u32, PriceError> {
        let reads = 1 + self.reads.fetch_add(1, Ordering::SeqCst);
        match item.as_str() {
            "pen" if reads.is_multiple_of(3) => Ok(reads),
            "paper" => Err(PriceError::Unknown),
            _ => Err(PriceError::Locked),
        }
    }

    async fn last_known(&self, item: String, error: PriceError) -> Result<u32, PriceError> {
        match item.as_str() {
            "ink" => Ok(1000),
            _ => Err(error),
        }
    }
}

/// A function on its own, with an error that knows nothing about Scafra.
#[retry(attempts = 2, delay = "1ms")]
async fn parse(text: &str) -> Result<u32, std::num::ParseIntError> {
    text.parse()
}

#[get("/prices/{item}")]
async fn price(prices: Arc<Prices>, item: Path<String>) -> Result<String> {
    if let Ok(number) = parse(&item).await {
        return Ok(number.to_string());
    }
    match prices.price(item.0).await {
        Ok(price) => Ok(format!(
            "{price} after {}",
            prices.reads.load(Ordering::SeqCst)
        )),
        Err(PriceError::Rejected(rejected)) => Err(rejected.into()),
        Err(error) => Ok(error.to_string()),
    }
}
