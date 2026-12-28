use scafra_macros::get;

struct Path<T>(T);

#[get("/orders/{order}")]
async fn line(Path((order, line)): Path<(u64, u64)>) -> String {
    format!("{order} {line}")
}

fn main() {}
