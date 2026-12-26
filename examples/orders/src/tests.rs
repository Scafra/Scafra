use std::sync::Mutex;

use scafra::{prelude::*, test::TestApp};

use crate::orders::{Order, Orders};

/// Keeps orders in memory, so these tests need no database.
#[derive(Default)]
struct FakeOrders(Mutex<Vec<Order>>);

fn fake_orders() -> Arc<dyn Orders> {
    Arc::new(FakeOrders::default())
}

#[scafra::data::async_trait]
impl Crud<Order, i64> for FakeOrders {
    async fn insert(&self, mut entity: Order) -> Result<Order, DataError> {
        let mut orders = self.0.lock().unwrap();
        entity.id = orders.len() as i64 + 1;
        orders.push(entity.clone());
        Ok(entity)
    }
    async fn find(&self, id: &i64) -> Result<Option<Order>, DataError> {
        let orders = self.0.lock().unwrap();
        Ok(orders.iter().find(|order| order.id == *id).cloned())
    }
    async fn update(&self, entity: &Order) -> Result<Order, DataError> {
        let mut orders = self.0.lock().unwrap();
        let order = orders
            .iter_mut()
            .find(|order| order.id == entity.id)
            .ok_or(DataError::NotFound)?;
        *order = entity.clone();
        Ok(entity.clone())
    }
    async fn delete(&self, _id: &i64) -> Result<bool, DataError> {
        Ok(false)
    }
    async fn list(&self, page: Page) -> Result<Slice<Order>, DataError> {
        Ok(Slice::from_rows(self.0.lock().unwrap().clone(), page))
    }
    async fn count(&self) -> Result<i64, DataError> {
        Ok(self.0.lock().unwrap().len() as i64)
    }
}

#[scafra::data::async_trait]
impl Orders for FakeOrders {
    async fn by_customer(&self, _: &str, page: Page) -> Result<Slice<Order>, DataError> {
        self.list(page).await
    }
    async fn record(&self, _: i64, _: &str) -> Result<(), DataError> {
        Ok(())
    }
}

#[scafra::test(replace(fake_orders))]
async fn an_order_is_placed_and_closed(app: TestApp) {
    let ada = app.as_user("ada");
    let order: Order = ada
        .post("/orders")
        .json(&order_from("ada@example.com", 1200))
        .await
        .assert_status(201)
        .json();
    assert_eq!(order.id, 1);

    ada.post("/orders/1/close").await.assert_status(403);
    let clerk = app.as_user("grace").with_roles(["clerk"]);
    clerk.post("/orders/1/close").await.assert_status(200);
    let again = clerk.post("/orders/1/close").await.assert_status(409);
    assert!(again.text().contains("order_closed"));
}

#[scafra::test(replace(fake_orders))]
async fn strangers_only_see_the_front_page(app: TestApp) {
    app.get("/").await.assert_status(200);
    app.get("/orders").await.assert_status(401);
    app.get("/customers/ada/orders").await.assert_status(401);
}

#[scafra::test(replace(fake_orders))]
async fn every_invalid_field_is_reported(app: TestApp) {
    let response = app
        .as_user("ada")
        .post("/orders")
        .json(&order_from("nobody", 0))
        .await
        .assert_status(400);
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json")
    );
    for field in ["\"customer\"", "\"totalCents\""] {
        assert!(response.text().contains(field), "{}", response.text());
    }
}

fn order_from(customer: &str, total_cents: i64) -> crate::orders::PlaceOrder {
    crate::orders::PlaceOrder {
        customer: customer.to_owned(),
        total_cents,
    }
}

/// Every test has a database of its own on one server: the one in
/// `SCAFRA_TEST_DATABASE_URL`, or a container that Scafra starts.
macro_rules! isolated {
    ($($name:ident)*) => {$(
        #[scafra::test]
        #[ignore = "needs Docker, Podman or SCAFRA_TEST_DATABASE_URL"]
        async fn $name(app: TestApp) {
            let ada = app.as_user("ada");
            let new = order_from("ada@example.com", 250);
            let order: Order = ada.post("/orders").json(&new).await.assert_status(201).json();
            assert_eq!(order.id, 1, "the database holds rows of another test");
        }
    )*};
}
isolated! {
    t00 t01 t02 t03 t04 t05 t06 t07 t08 t09 t10 t11 t12 t13 t14 t15 t16 t17 t18 t19
    t20 t21 t22 t23 t24 t25 t26 t27 t28 t29 t30 t31 t32 t33 t34 t35 t36 t37 t38 t39
    t40 t41 t42 t43 t44 t45 t46 t47 t48 t49 t50 t51 t52 t53 t54 t55 t56 t57 t58 t59
    t60 t61 t62 t63 t64 t65 t66 t67 t68 t69 t70 t71 t72 t73 t74 t75 t76 t77 t78 t79
    t80 t81 t82 t83 t84 t85 t86 t87 t88 t89 t90 t91 t92 t93 t94 t95 t96 t97 t98 t99
}
