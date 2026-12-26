use scafra::prelude::*;

#[service]
pub struct Prices {}

#[service]
pub struct Stock {
    prices: Arc<Prices>,
}

#[service]
pub struct Orders {
    prices: Arc<Prices>,
    stock: Arc<Stock>,
}

#[get("/one")]
async fn one(prices: Arc<Prices>) -> &'static str {
    drop(prices);
    "ok"
}

#[get("/three")]
async fn three(prices: Arc<Prices>, stock: Arc<Stock>, orders: Arc<Orders>) -> &'static str {
    assert!(Arc::ptr_eq(&prices, &stock.prices));
    assert!(Arc::ptr_eq(&stock, &orders.stock) && Arc::ptr_eq(&prices, &orders.prices));
    "ok"
}

#[scafra::main]
async fn main() {}

#[cfg(test)]
mod tests {
    use scafra::test::TestApp;

    /// How often memory is asked for while this request is answered.
    async fn allocations(app: &TestApp, path: &str) -> u64 {
        let mut count = 0;
        let mut request = std::pin::pin!(async { app.get(path).await.assert_status(200) });
        std::future::poll_fn(|context| {
            let mut answer = None;
            let used = allocation_counter::measure(|| {
                answer = Some(std::future::Future::poll(request.as_mut(), context).map(drop));
            });
            count += used.count_total;
            answer.unwrap()
        })
        .await;
        count
    }

    /// Each component that a route asks for is a pointer that is counted up. Nothing
    /// is looked up, and nothing is made.
    #[scafra::test]
    async fn more_components_in_a_route_ask_for_no_more_memory(app: TestApp) {
        for path in ["/one", "/three"] {
            allocations(&app, path).await;
        }
        let one = allocations(&app, "/one").await;
        let three = allocations(&app, "/three").await;
        assert!(one > 0);
        assert_eq!(three, one);
    }
}
