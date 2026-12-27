use scafra::prelude::*;

/// Nothing in the application uses it yet; the test keeps it in the graph.
#[service]
pub struct OrderReport {}

impl OrderReport {
    pub fn total(&self) -> u32 {
        3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[scafra::test]
    async fn a_test_below_src_main_takes_a_component(report: Arc<OrderReport>) {
        assert_eq!(report.total(), 3);
    }
}
