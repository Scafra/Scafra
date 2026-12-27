//! Customers that share an application and never see the rows of each other.

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
};

use sqlx::Pool;

use crate::{driver::Driver, migrations::Migrations, DataError, PoolOptions};

tokio::task_local! {
    static CURRENT: Option<Tenant>;
}

/// The name of one customer: 1 to 63 lowercase letters, digits, `-` and `_`,
/// with a letter or a digit first.
///
/// The name becomes part of the name of a schema or a database, so nothing
/// else is accepted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tenant(Arc<str>);

/// The text is not the name of a [`Tenant`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a tenant has 1 to 63 lowercase letters, digits, `-` and `_`")]
pub struct InvalidTenant;

/// Finds the tenant of the running request. The application gives one to its
/// runtime.
#[doc(hidden)]
#[derive(Clone)]
pub struct TenantOfRequest(pub Arc<dyn Fn() -> Option<Tenant> + Send + Sync>);

impl Tenant {
    /// A tenant with this name: small letters, digits, `-` and `_`.
    pub fn new(name: impl AsRef<str>) -> Result<Self, InvalidTenant> {
        let name = name.as_ref();
        let allowed = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_');
        let starts = |byte: &u8| byte.is_ascii_alphanumeric();
        if name.len() > 63
            || !name.bytes().all(allowed)
            || !name.as_bytes().first().is_some_and(starts)
        {
            return Err(InvalidTenant);
        }
        Ok(Self(name.into()))
    }

    /// The name.
    pub fn name(&self) -> &str {
        &self.0
    }

    /// The tenant of the running work: from [`Tenant::scope`], or from the
    /// request as `data.tenants.from` says.
    pub fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).unwrap_or_else(|_| {
            let application = scafra_foundation::current::application()?;
            let find = application.get::<TenantOfRequest>()?;
            (find.0)()
        })
    }

    /// Runs work for this tenant, such as a job. The database is chosen again
    /// for each query, but a transaction belongs to the tenant it began with.
    pub async fn scope<F: Future>(self, work: F) -> F::Output {
        CURRENT.scope(Some(self), work).await
    }

    /// Runs work for nobody, also inside a request of a tenant.
    pub async fn without<F: Future>(work: F) -> F::Output {
        CURRENT.scope(None, work).await
    }
}

impl fmt::Display for Tenant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Used by generated code for a column with `#[tenant]`.
pub fn current_tenant() -> Result<String, DataError> {
    match Tenant::current() {
        Some(tenant) => Ok(tenant.name().to_owned()),
        None => Err(DataError::NoTenant),
    }
}

/// Stops the build when a query reads an entity with `#[tenant]` and does not
/// say for whom.
pub const fn require_tenant(needed: bool, used: bool) {
    assert!(
        !needed || used,
        "the type belongs to a tenant, so the query must compare its column with `:tenant`\n  help: `scafra explain SCF0308` tells more"
    );
}

/// How the tenants of a [`crate::Db`] are kept apart.
pub(crate) enum Separation<D: Driver> {
    /// A schema in the same database, for PostgreSQL.
    Schema,
    Database(Arc<Pools<D>>),
}

impl<D: Driver> Clone for Separation<D> {
    fn clone(&self) -> Self {
        match self {
            Self::Schema => Self::Schema,
            Self::Database(pools) => Self::Database(Arc::clone(pools)),
        }
    }
}

/// The databases of the tenants, which are connected when they are used.
pub(crate) struct Pools<D: Driver> {
    /// The address, with `{tenant}` for the name.
    address: String,
    options: PoolOptions,
    opened: Mutex<HashMap<Tenant, Opened<D>>>,
}

type Opened<D> = Arc<tokio::sync::OnceCell<Pool<D>>>;

/// The place of the name in the address of a database.
pub(crate) const PLACE: &str = "{tenant}";

impl<D: Driver> Pools<D> {
    pub(crate) fn new(address: String, options: PoolOptions) -> Self {
        Self {
            address,
            options,
            opened: Mutex::default(),
        }
    }

    pub(crate) async fn of(&self, tenant: &Tenant) -> Result<Pool<D>, DataError> {
        let cell = {
            let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(opened.entry(tenant.clone()).or_default())
        };
        let connect = || async {
            let address = self.address.replace(PLACE, tenant.name());
            D::connect(&address, &self.options).await
        };
        let pool = cell.get_or_try_init(connect).await;
        if pool.is_err() {
            // An unknown name does not stay in memory.
            let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
            if opened.get(tenant).is_some_and(|cell| cell.get().is_none()) {
                opened.remove(tenant);
            }
        }
        Ok(pool?.clone())
    }

    pub(crate) async fn close(&self) {
        let opened =
            std::mem::take(&mut *self.opened.lock().unwrap_or_else(PoisonError::into_inner));
        for pool in opened.into_values().filter_map(|cell| cell.get().cloned()) {
            pool.close().await;
        }
    }
}

impl<D: Driver> crate::Db<D> {
    /// Keeps each tenant in a schema with its name, in the same database. The
    /// schema `public` has what they share. Only for PostgreSQL.
    ///
    /// The pool must be made with [`PoolOptions::schemas`].
    pub fn with_tenant_schemas(mut self) -> Result<Self, DataError> {
        if D::DIALECT != crate::Dialect::Postgres {
            return Err(DataError::Unsupported(
                "only PostgreSQL has schemas in a database; use `data.tenants.mode: database`",
            ));
        }
        self.separation = Some(Separation::Schema);
        Ok(self)
    }

    /// Keeps each tenant in a database of its own. The address has `{tenant}`
    /// in the place of the name.
    pub fn with_tenant_databases(
        mut self,
        address: &str,
        options: PoolOptions,
    ) -> Result<Self, DataError> {
        if !address.contains(PLACE) {
            return Err(DataError::Unavailable(sqlx::Error::Configuration(
                "the address for the databases of tenants needs `{tenant}`".into(),
            )));
        }
        let pools = Pools::new(address.to_owned(), options);
        self.separation = Some(Separation::Database(Arc::new(pools)));
        Ok(self)
    }

    /// Makes the schema of a tenant when it is missing, and runs migrations in
    /// its schema or database. A database must exist, except with SQLite.
    pub async fn prepare_tenant(
        &self,
        tenant: &Tenant,
        migrations: &Migrations,
    ) -> Result<(), DataError>
    where
        i64: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
        Vec<u8>: sqlx::Type<D> + for<'r> sqlx::Decode<'r, D>,
    {
        match &self.separation {
            Some(Separation::Schema) => {
                let pool = D::pool_in_schema(self.pool(), tenant.name()).await?;
                let result = migrations.run(&pool).await;
                pool.close().await;
                result
            }
            Some(Separation::Database(pools)) => migrations.run(&pools.of(tenant).await?).await,
            None => Err(DataError::Unsupported(
                "set `data.tenants.mode` to `schema` or `database`",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_in_an_address_and_in_sql() {
        for name in ["acme", "a", "3m", "north-sea_2", &"x".repeat(63)] {
            assert!(Tenant::new(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "Acme",
            "a b",
            "a\"b",
            "../b",
            "a/b",
            "a?x=1",
            "-a",
            "_a",
            "æ",
            &"x".repeat(64),
        ] {
            assert_eq!(Tenant::new(name), Err(InvalidTenant), "{name}");
        }
    }

    #[tokio::test]
    async fn the_innermost_scope_counts() {
        assert_eq!(Tenant::current(), None);
        let tenant = |name| Tenant::new(name).unwrap();
        tenant("a")
            .scope(async {
                assert_eq!(current_tenant().unwrap(), "a");
                tenant("b")
                    .scope(async { assert_eq!(current_tenant().unwrap(), "b") })
                    .await;
                Tenant::without(async { assert!(current_tenant().is_err()) }).await;
            })
            .await;
    }
}
