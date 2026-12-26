use scafra::prelude::*;

use crate::catalog;

#[service]
pub struct Shelves {}

impl Shelves {
    pub fn free(&self) -> u32 {
        catalog::PRODUCTS * 2
    }
}
