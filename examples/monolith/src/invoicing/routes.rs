use scafra::prelude::*;

use super::ledger::{Invoice, Invoices};

/// Only for the office.
#[controller("/invoices", authenticated)]
pub struct InvoiceController {
    invoices: Arc<dyn Invoices>,
}

#[routes]
impl InvoiceController {
    /// All invoices. `?status=open&sort=due_on` works too.
    #[get("/")]
    async fn list(&self, search: Search<Invoice>) -> Result<Json<Slice<Invoice>>> {
        Ok(Json(self.invoices.search(&search).await?))
    }

    /// The money has arrived. Twice is the same as once.
    #[post("/{id}/paid")]
    async fn paid(&self, Path(id): Path<i64>) -> Result<Json<Invoice>> {
        self.invoices.pay(id).await?;
        Ok(Json(self.invoices.get(&id).await?))
    }
}
