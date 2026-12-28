use scafra_macros::routes;

struct Path<T>(T);

struct Orders;

#[routes]
impl Orders {
    #[get("/{order}/lines/{line}")]
    async fn line(&self, Path((order,)): Path<(u64,)>) -> String {
        order.to_string()
    }
}

fn main() {}
