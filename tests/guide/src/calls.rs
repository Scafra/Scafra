use scafra::prelude::*;
use scafra_client::{http_client, ClientError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Payment {
    pub id: i64,
}

// [client]
#[http_client("payments")]
pub trait Payments {
    #[get("/payments/{id}")]
    async fn find(&self, id: i64) -> Result<Option<Json<Payment>>, ClientError>;
}
// [/client]
