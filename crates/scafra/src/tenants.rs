//! Which customer a request belongs to, and where the rows of each one are.

#[cfg(feature = "web")]
use std::sync::Arc;

use scafra_config::{TenantMode, TenantSource, TenantsConfig};
#[cfg(feature = "web")]
use scafra_data::{__private::TenantOfRequest, Tenant};
use scafra_data::{DataError, Db, PoolOptions};

use crate::__private::GraphContext;

/// Prepares the database for `data.tenants`.
pub(crate) fn separate(
    context: &GraphContext,
    config: &TenantsConfig,
    options: PoolOptions,
    database: Db,
) -> Result<Db, DataError> {
    if let Some(source) = config.from {
        install(context, source, config);
    }
    match config.mode {
        TenantMode::Row => Ok(database),
        TenantMode::Schema => database.with_tenant_schemas(),
        TenantMode::Database => {
            let address = config.url.as_ref().map(|url| url.expose().to_owned());
            database.with_tenant_databases(&address.unwrap_or_default(), options)
        }
    }
}

#[cfg(not(feature = "web"))]
fn install(_context: &GraphContext, _source: TenantSource, _config: &TenantsConfig) {}

#[cfg(feature = "web")]
tokio::task_local! {
    /// What the request says. It is only a claim until the user is known.
    static ASKED: Option<Tenant>;
}

#[cfg(feature = "web")]
fn install(context: &GraphContext, source: TenantSource, config: &TenantsConfig) {
    let find = move || {
        // The tenant of a user whose login has run out is not known any more,
        // so a request cannot name another one for that user either.
        #[cfg(feature = "security")]
        if crate::CurrentUser::has_expired_caller() {
            return None;
        }
        #[cfg(feature = "security")]
        let own = {
            let user = crate::CurrentUser::current();
            user.and_then(|user| user.tenant().and_then(|name| Tenant::new(name).ok()))
        };
        #[cfg(not(feature = "security"))]
        let own: Option<Tenant> = None;
        if source == TenantSource::User {
            return own;
        }
        let asked = ASKED.try_with(Clone::clone).ok().flatten()?;
        // A user of one customer cannot ask for another one.
        (own.is_none() || own.as_ref() == Some(&asked)).then_some(asked)
    };
    let runtime = context.runtime();
    runtime.share(TenantOfRequest(Arc::new(find)));
    if source == TenantSource::User {
        return;
    }
    // A web socket stays with the tenant that it was opened for.
    runtime.change::<scafra_foundation::carried::Carriers>(|carriers| {
        carriers.add("tenant", carry_asked);
    });
    let (header, domain) = (config.header.clone(), config.domain.clone());
    let read = move |request: &axum::extract::Request| {
        let headers = request.headers();
        let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let name = if source == TenantSource::Header {
            text(&header)?
        } else {
            let host = request.uri().host().or_else(|| text("host"))?;
            let host = host.split(':').next().unwrap_or_default();
            host.strip_suffix(&domain)?.strip_suffix('.')?
        };
        Tenant::new(name.to_ascii_lowercase()).ok()
    };
    let read = Arc::new(read);
    runtime.change::<crate::web::OuterLayers>(|layers| {
        layers.0.push(Arc::new(move |router: axum::Router| {
            let read = Arc::clone(&read);
            router.layer(axum::middleware::from_fn(
                move |request: axum::extract::Request, next: axum::middleware::Next| {
                    let asked = read(&request);
                    ASKED.scope(asked, next.run(request))
                },
            ))
        }));
    });
}

#[cfg(feature = "web")]
fn carry_asked() -> Option<scafra_foundation::carried::Carried> {
    let asked = ASKED.try_with(Clone::clone).ok()?;
    let enter = move |work: &mut dyn FnMut()| ASKED.sync_scope(asked.clone(), work);
    Some(scafra_foundation::carried::Carried::new(enter))
}
