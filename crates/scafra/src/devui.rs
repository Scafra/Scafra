//! The Dev UI, in debug builds and outside of production only.
//!
//! It is at `http://localhost:<port>/_scafra` and answers only this computer.

use serde::{Deserialize, Serialize};

use crate::{__private::GraphContext, Config};

/// The section `devui` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "devui")]
#[serde(default, deny_unknown_fields)]
pub struct DevUiSettings {
    /// Release builds and profiles for production never have it.
    pub enabled: bool,
}

impl Default for DevUiSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

pub(crate) fn is_enabled(context: &GraphContext) -> bool {
    cfg!(debug_assertions)
        && !context.is_test()
        && !crate::launch::is_production(context)
        && crate::__private::load_settings::<DevUiSettings>(context)
            .is_ok_and(|settings| settings.enabled)
}

/// A profile for production that asks for it is a mistake.
pub(crate) fn problem(context: &GraphContext) -> Option<String> {
    let asked = context.loader().lookup("devui.enabled").ok().flatten();
    (asked.as_deref() == Some("true"))
        .then(|| "devui.enabled: the Dev UI is for development".to_owned())
}

/// Puts the pages in front of the application, so none of its layers and
/// routes changes them.
#[cfg(debug_assertions)]
pub(crate) fn install(
    context: &GraphContext,
    router: crate::web::FinalizedRouter,
) -> crate::web::FinalizedRouter {
    use axum::{
        extract::Request,
        middleware::{from_fn, Next},
    };
    use tower::ServiceExt;

    let pages = scafra_devui::router(context.runtime().clone());
    router.map(|router| {
        router.layer(from_fn(move |request: Request, next: Next| {
            let pages = pages.clone();
            async move {
                let path = request.uri().path();
                let is_page = path
                    .strip_prefix(scafra_devui::PATH)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                if is_page {
                    let Ok(response) = pages.oneshot(request).await;
                    response
                } else {
                    next.run(request).await
                }
            }
        }))
    })
}
