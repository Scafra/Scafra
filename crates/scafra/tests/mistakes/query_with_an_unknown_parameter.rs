use scafra::prelude::*;

#[repository]
trait Names {
    #[query("select 1 where 1 = :other")]
    async fn find(&self, name: String) -> Result<Vec<i64>, DataError>;
}

fn main() {}
