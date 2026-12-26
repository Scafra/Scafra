use scafra::{data::Databases, prelude::*};

#[derive(Debug, Clone, Entity)]
#[entity(table = "sales", migrations = "reporting")]
pub struct Sale {
    #[id]
    pub id: i64,
    pub total: i64,
}

// [reporting]
pub struct Reporting;

#[provides]
#[qualifier(Reporting)]
pub async fn reporting(databases: Databases) -> Result<Db, DataError> {
    databases
        .open_with("reporting", &scafra::migrations!("reporting"))
        .await
}

#[repository(migrations = "reporting")]
#[qualifier(Reporting)]
pub trait Sales: Crud<Sale, i64> {
    #[query("select * from sales where total >= :least")]
    async fn large(&self, least: i64) -> Result<Vec<Sale>, DataError>;
}
// [/reporting]
