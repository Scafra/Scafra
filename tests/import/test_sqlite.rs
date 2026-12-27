use std::sync::Arc;
use scafra::{prelude::*, data::{chrono::{NaiveDate, Utc}}};
use crate::{customer::*, order::*, country::*, order_tag::*, option::*};
type Any = Box<dyn std::error::Error + Send + Sync>;

#[scheduled(cron = "0 0 1 1 *")]
async fn check(customers: Arc<dyn Customers>, orders: Arc<dyn Orders>, countries: Arc<dyn Countries>, tags: Arc<dyn OrderTags>, options: Arc<dyn Options>, db: Db) -> Result<(), Any> {
    let day = NaiveDate::from_ymd_opt(2020, 2, 3).unwrap();

    let c = customers.insert(Customer { customer_id: 0, full_name: "Ada".into(), email: None, balance: 12.5, active: true, created_at: Utc::now() }).await?;
    let mut o = orders.insert(Order { id: 0, customer: c.customer_id, state: "new".into(), r#type: Some(3), placed: day, note: None, total: 2.0 }).await?;
    o.total = 4.0; let o = orders.update(&o).await?; assert_eq!(orders.get(&o.id).await?.total, 4.0);
    db.statement("insert into order_tags values (?, 'x', 1.5)").bind(o.id).execute().await?;
    assert_eq!(tags.some(10, 0).await?[0].weight, Some(1.5));
    countries.insert(Country { code: "DK".into(), name: "Denmark".into() }).await?;
    assert_eq!(countries.get(&"DK".to_owned()).await?.name, "Denmark");
    let option = options.insert(OptionRow { id: 0, value: "a".into() }).await?;
    assert_eq!(option.id, 1);
    Ok(())
}
#[cfg(test)]
#[scafra::test]
async fn the_old_database_works(app: scafra::test::TestApp) { app.run_job("check").await; }

