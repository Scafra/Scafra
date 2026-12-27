use scafra_macros::put;

struct Path<T>(T);
struct Json<T>(T);

#[put("/orders/{id}")]
async fn change(Json(name): Json<String>, Path(id): Path<u64>) -> String {
    format!("{id} {name}")
}

fn main() {}
