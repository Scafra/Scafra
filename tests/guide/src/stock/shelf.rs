use scafra::prelude::*;

#[service]
pub struct Shelves;

impl Shelves {
    pub fn free(&self) -> u32 {
        3
    }
}
