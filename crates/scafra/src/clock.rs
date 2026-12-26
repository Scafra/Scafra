//! The time of the application. Inject [`Clock`] where the time matters, and
//! move it in tests with [`TestApp::advance`](crate::test::TestApp::advance).

pub use scafra_foundation::clock::*;

use crate::__private::GraphContext;

#[doc(hidden)]
pub async fn default_clock(context: &GraphContext) -> Clock {
    context.clock()
}
