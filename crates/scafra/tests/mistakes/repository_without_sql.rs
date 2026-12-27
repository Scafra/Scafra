use scafra::prelude::*;

#[repository]
trait Names {
    async fn popular(&self) -> Result<Vec<i64>, DataError>;
}

fn main() {}
