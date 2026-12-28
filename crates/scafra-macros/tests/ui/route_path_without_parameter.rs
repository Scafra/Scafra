use scafra_macros::get;

struct Path<T>(T);

#[get("/orders")]
async fn order(Path(id): Path<u64>) -> String {
    id.to_string()
}

fn main() {}
