use std::sync::Arc;
use scafra::{prelude::*, data::{chrono::{NaiveDate, Utc}}};
use crate::{customer::*, order::*, country::*, order_tag::*, option::*};
type Any = Box<dyn std::error::Error + Send + Sync>;

#[scheduled(cron = "0 0 1 1 *")]
async fn check(customers: Arc<dyn Customers>, orders: Arc<dyn Orders>, countries: Arc<dyn Countries>, tags: Arc<dyn OrderTags>, options: Arc<dyn Options>, db: Db) -> Result<(), Any> {
    let day = NaiveDate::from_ymd_opt(2020, 2, 3).unwrap();

    let c = customers.insert(Customer { customer_id: 0, full_name: "Ada".into(), email: None, balance: "12.50".parse()?, tags: vec!["a".into()], address: Some("10.0.0.1/32".into()), extra: Some(serde_json::json!({"a": 1})), created_at: Utc::now() }).await?;
    assert_eq!(c.address.as_deref(), Some("10.0.0.1/32"));
    let mut o = orders.insert(Order { id: Default::default(), customer: c.customer_id, state: crate::choices::OrderState::InProgress, r#type: Some(3), placed: day, due: None, note: None, waited: Some("1 day".into()), total: 2.0 }).await?;
    o.total = 4.0; o.state = crate::choices::OrderState::Shipped; let o = orders.update(&o).await?; assert_eq!(orders.get(&o.id).await?.total, 4.0);
    let c2 = customers.insert(Customer { email: Some("x".into()), extra: None, address: None, ..c }).await?;
    assert_eq!((c2.extra, c2.balance.to_string().as_str()), (None, "12.50"));
    db.statement("insert into order_tags select id, 'x', 1.5, state from orders").execute().await?;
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

