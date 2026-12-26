use scafra_macros::Labels;

// A value in a variant would give a new series for each order.
#[derive(Labels)]
enum Channel {
    Order(u32),
}

fn main() {}
