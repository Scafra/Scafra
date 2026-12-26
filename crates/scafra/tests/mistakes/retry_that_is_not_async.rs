use scafra::prelude::*;

#[retry]
fn fetch() -> Result<(), std::io::Error> {
    Ok(())
}

fn main() {}
