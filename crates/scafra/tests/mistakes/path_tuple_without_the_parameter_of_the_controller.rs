use scafra::prelude::*;

#[controller("/orders/{order}")]
struct Lines;

#[routes]
impl Lines {
    #[get("/lines/{line}")]
    async fn line(&self, Path((line,)): Path<(u64,)>) -> String {
        line.to_string()
    }
}

fn main() {}
