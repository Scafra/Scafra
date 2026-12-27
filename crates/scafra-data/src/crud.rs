use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{search::Search, DataError, Entity};

/// The common operations on one table.
///
/// Add it to a trait with `#[repository]` and the implementation is written
/// for you. Implement it yourself for a fake in a test.
#[async_trait]
pub trait Crud<E: Entity<Id = Id>, Id: Send + Sync + 'static>: Send + Sync {
    /// Saves a new row and returns it with the values the database added.
    async fn insert(&self, entity: E) -> Result<E, DataError>;
    /// Returns `None` when the row does not exist.
    async fn find(&self, id: &Id) -> Result<Option<E>, DataError>;
    /// Replaces every column. Fails with [`DataError::NotFound`] when the row
    /// does not exist, and with [`DataError::Stale`] when the entity has a
    /// `#[version]` and somebody else changed the row first.
    async fn update(&self, entity: &E) -> Result<E, DataError>;
    /// Returns `false` when the row did not exist.
    async fn delete(&self, id: &Id) -> Result<bool, DataError>;
    /// One page in the order of the ids.
    async fn list(&self, page: Page) -> Result<Slice<E>, DataError>;
    /// How many rows there are.
    async fn count(&self) -> Result<i64, DataError>;

    /// Like `find`, but a missing row is an error. In a route it becomes 404.
    async fn get(&self, id: &Id) -> Result<E, DataError> {
        self.find(id).await?.ok_or(DataError::NotFound)
    }

    /// The rows that exist, in no particular order. A repository uses one
    /// query for all of them.
    async fn find_many(&self, ids: &[Id]) -> Result<Vec<E>, DataError> {
        let mut found = Vec::new();
        for id in ids {
            found.extend(self.find(id).await?);
        }
        Ok(found)
    }

    /// Saves many rows, one after another. Use it inside a transaction when they
    /// belong together.
    async fn insert_all(&self, entities: Vec<E>) -> Result<Vec<E>, DataError> {
        let mut saved = Vec::with_capacity(entities.len());
        for entity in entities {
            saved.push(self.insert(entity).await?);
        }
        Ok(saved)
    }

    /// One page with the filters and the order that the client asked for.
    async fn search(&self, search: &Search<E>) -> Result<Slice<E>, DataError> {
        if search.is_plain() {
            return self.list(search.page()).await;
        }
        Err(DataError::Unsupported(
            "this implementation of `Crud` has no `search`",
        ))
    }
}

/// Which part of a list to read. Works as `Query<Page>` in a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct Page {
    /// Starts at 0.
    pub page: u32,
    /// Items per page, from 1 to 100.
    pub size: u32,
}

impl Default for Page {
    fn default() -> Self {
        Self { page: 0, size: 20 }
    }
}

impl Page {
    /// A client cannot ask for more than this.
    pub const MAX_SIZE: u32 = 100;

    /// The page with this number, counted from 0.
    pub fn new(page: u32, size: u32) -> Self {
        Self { page, size }
    }

    /// The size after limits, so a client cannot ask for the whole table.
    pub fn limit(&self) -> i64 {
        i64::from(self.size.clamp(1, Self::MAX_SIZE))
    }

    /// How many rows are before the page.
    pub fn offset(&self) -> i64 {
        i64::from(self.page) * self.limit()
    }
}

/// One page of a list. It knows if there is more, but not the total, which is
/// slow to count in a large table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Slice<T> {
    /// The rows.
    pub items: Vec<T>,
    /// The number of the page, counted from 0.
    pub page: u32,
    /// How many rows a page has.
    pub size: u32,
    /// Whether there is a page after this one.
    pub has_next: bool,
}

impl<T> Slice<T> {
    /// `items` holds one row more than the page when there is a next page.
    pub fn from_rows(mut items: Vec<T>, page: Page) -> Self {
        let size = page.limit();
        let limit = usize::try_from(size).unwrap_or(usize::MAX);
        let has_next = items.len() > limit;
        items.truncate(limit);
        Self {
            items,
            page: page.page,
            size: u32::try_from(size).unwrap_or(Page::MAX_SIZE),
            has_next,
        }
    }

    /// Changes every row, such as to what a client may see.
    pub fn map<U>(self, convert: impl FnMut(T) -> U) -> Slice<U> {
        Slice {
            items: self.items.into_iter().map(convert).collect(),
            page: self.page,
            size: self.size,
            has_next: self.has_next,
        }
    }
}

/// Called by the generated repositories.
#[doc(hidden)]
pub mod operations {
    use sqlx::{SqlSafeStr, SqlStr};

    use super::*;
    use crate::{
        driver::{trusted, Driver},
        entity::Stored,
        query::{encode, execute, fetch_all, fetch_optional, fetch_scalar, Bindings},
        record::Measure,
        search::Operator,
        Db, Tenant,
    };

    fn fixed(sql: &'static str) -> SqlStr {
        sql.into_sql_str()
    }

    /// For the last parameter of a statement on an entity with `#[tenant]`.
    fn bind_tenant<E: Stored<D>, D: Driver>(bindings: &mut Bindings<D>) -> Result<(), DataError> {
        for_someone::<E, D>()?;
        E::bind_tenant(&mut bindings.0).map_err(encode)
    }

    /// Rows of tenants are only for work that has one.
    fn for_someone<E: Stored<D>, D: Driver>() -> Result<(), DataError> {
        if E::statements().tenant.is_some() && Tenant::current().is_none() {
            return Err(DataError::NoTenant);
        }
        Ok(())
    }

    pub async fn insert<E: Stored<D>, D: Driver>(db: &Db<D>, entity: &E) -> Result<E, DataError> {
        for_someone::<E, D>()?;
        let statements = E::statements();
        let mut bindings = Bindings::<D>::default();
        entity.bind_insert(&mut bindings.0).map_err(encode)?;
        if !Bindings::<D>::POSITIONAL {
            return fetch_optional(db, fixed(statements.insert), bindings)
                .await?
                .ok_or(DataError::NotFound);
        }
        // MySQL cannot return the row, so it is read on the same connection.
        let row = {
            let mut connection = db.lease().await?;
            {
                let measure = Measure::start(db, &fixed(statements.insert));
                let result =
                    D::execute(&mut connection, fixed(statements.insert), bindings.0).await;
                measure.end(result).map_err(crate::query::failed)?;
            }
            let (sql, bindings) = match statements.inserted {
                Some(sql) => (sql, Bindings::<D>::default()),
                None => (statements.find, by_id::<E, D>(entity.id())?),
            };
            let measure = Measure::start(db, &fixed(sql));
            let result = D::fetch_optional(&mut connection, fixed(sql), bindings.0).await;
            measure.end(result).map_err(crate::query::failed)?
        };
        Ok(E::from_query(&row.ok_or(DataError::NotFound)?)?)
    }

    pub async fn find<E: Stored<D>, D: Driver>(
        db: &Db<D>,
        id: &E::Id,
    ) -> Result<Option<E>, DataError> {
        fetch_optional(db, fixed(E::statements().find), by_id::<E, D>(id)?).await
    }

    pub async fn find_many<E: Stored<D>, D: Driver>(
        db: &Db<D>,
        ids: &[E::Id],
    ) -> Result<Vec<E>, DataError> {
        in_list(db, E::statements(), E::statements().id, ids, E::bind_id).await
    }

    /// `select ... where column in (...)` for any number of ids. One query for
    /// each part that the database can take.
    pub(crate) async fn in_list<E: Stored<D>, D: Driver, I>(
        db: &Db<D>,
        statements: &crate::entity::Statements,
        column: &str,
        ids: &[I],
        bind: impl Fn(&I, &mut D::Arguments) -> Result<(), sqlx::error::BoxDynError>,
    ) -> Result<Vec<E>, DataError> {
        const MOST: usize = 16_384;
        let mut found = Vec::new();
        for part in ids.chunks(MOST) {
            let Some(last) = part.last() else { continue };
            // The last id is repeated up to a power of two, so the database
            // only sees a few different statements.
            let size = part.len().next_power_of_two();
            let mut bindings = Bindings::<D>::default();
            let mut sql = format!("{} where {column} in (", statements.select);
            for position in 0..size {
                if position > 0 {
                    sql.push_str(", ");
                }
                sql.push_str(&D::DIALECT.parameter(position + 1));
                bind(part.get(position).unwrap_or(last), &mut bindings.0).map_err(encode)?;
            }
            sql.push(')');
            if let Some(tenant) = statements.tenant {
                let parameter = D::DIALECT.parameter(size + 1);
                sql.push_str(&format!(" and {tenant} = {parameter}"));
                bind_tenant::<E, D>(&mut bindings)?;
            }
            sql.push_str(&format!(" order by {}", statements.id));
            found.extend(fetch_all::<E, D>(db, trusted(sql), bindings).await?);
        }
        Ok(found)
    }

    pub async fn update<E: Stored<D>, D: Driver>(db: &Db<D>, entity: &E) -> Result<E, DataError> {
        let statements = E::statements();
        let mut bindings = Bindings::<D>::default();
        entity.bind_update(&mut bindings.0).map_err(encode)?;
        bind_tenant::<E, D>(&mut bindings)?;
        let saved = if Bindings::<D>::POSITIONAL {
            if execute(db, fixed(statements.update), bindings).await? > 0 {
                find(db, entity.id()).await?
            } else {
                None
            }
        } else {
            fetch_optional(db, fixed(statements.update), bindings).await?
        };
        match saved {
            Some(saved) => Ok(saved),
            None if statements.versioned && find::<E, D>(db, entity.id()).await?.is_some() => {
                Err(DataError::Stale)
            }
            None => Err(DataError::NotFound),
        }
    }

    pub async fn delete<E: Stored<D>, D: Driver>(
        db: &Db<D>,
        id: &E::Id,
    ) -> Result<bool, DataError> {
        Ok(execute(db, fixed(E::statements().delete), by_id::<E, D>(id)?).await? > 0)
    }

    pub async fn list<E: Stored<D>, D: Driver>(
        db: &Db<D>,
        page: Page,
    ) -> Result<Slice<E>, DataError>
    where
        i64: sqlx::Type<D> + for<'q> sqlx::Encode<'q, D>,
    {
        let mut bindings = Bindings::<D>::default();
        bind_tenant::<E, D>(&mut bindings)?;
        bindings.add(page.limit() + 1)?;
        bindings.add(page.offset())?;
        let rows = fetch_all(db, fixed(E::statements().list), bindings).await?;
        Ok(Slice::from_rows(rows, page))
    }

    /// Names of columns come from the entity and values are parameters, so
    /// nothing that a client writes becomes SQL.
    pub async fn search<E: Stored<D>, D: Driver>(
        db: &Db<D>,
        search: &Search<E>,
    ) -> Result<Slice<E>, DataError>
    where
        i64: sqlx::Type<D> + for<'q> sqlx::Encode<'q, D>,
        String: sqlx::Type<D> + for<'q> sqlx::Encode<'q, D>,
    {
        let statements = E::statements();
        let mut bindings = Bindings::<D>::default();
        let mut sql = statements.select.to_owned();
        let mut position = 0;
        let mut next = || {
            position += 1;
            D::DIALECT.parameter(position)
        };
        let mut separators = std::iter::once(" where ").chain(std::iter::repeat(" and "));
        let mut separator = || separators.next().unwrap_or(" and ");
        if let Some(tenant) = statements.tenant {
            sql.push_str(&format!("{}{tenant} = {}", separator(), next()));
        }
        bind_tenant::<E, D>(&mut bindings)?;
        for filter in &search.filters {
            let column = D::DIALECT.quote(E::SEARCH[filter.column].column);
            sql.push_str(separator());
            if filter.operator == Operator::Contains {
                sql.push_str(&format!("{column} like {} escape '!'", next()));
                let text = ["!", "%", "_"]
                    .iter()
                    .fold(filter.value.clone(), |text, special| {
                        text.replace(special, &format!("!{special}"))
                    });
                bindings.add(format!("%{text}%"))?;
            } else {
                sql.push_str(&format!("{column} {} {}", filter.operator.sql(), next()));
                E::bind_search(filter.column, &filter.value, &mut bindings.0).map_err(encode)?;
            }
        }
        sql.push_str(" order by ");
        for order in &search.sort {
            let column = D::DIALECT.quote(E::SEARCH[order.column].column);
            let direction = if order.descending { "desc" } else { "asc" };
            sql.push_str(&format!("{column} {direction}, "));
        }
        // The id last, so a row is never on two pages.
        sql.push_str(&format!("{} limit {}", statements.id, next()));
        sql.push_str(&format!(" offset {}", next()));
        let page = search.page();
        bindings.add(page.limit() + 1)?;
        bindings.add(page.offset())?;
        let rows = fetch_all(db, trusted(sql), bindings).await?;
        Ok(Slice::from_rows(rows, page))
    }

    pub async fn count<E: Stored<D>, D: Driver>(db: &Db<D>) -> Result<i64, DataError>
    where
        i64: crate::FromQuery<D>,
    {
        let mut bindings = Bindings::default();
        bind_tenant::<E, D>(&mut bindings)?;
        fetch_scalar(db, fixed(E::statements().count), bindings).await
    }

    fn by_id<E: Stored<D>, D: Driver>(id: &E::Id) -> Result<Bindings<D>, DataError> {
        let mut bindings = Bindings::default();
        E::bind_id(id, &mut bindings.0).map_err(encode)?;
        bind_tenant::<E, D>(&mut bindings)?;
        Ok(bindings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_limited_and_knows_if_there_is_more() {
        let page = Page::new(2, 5000);
        assert_eq!((page.limit(), page.offset()), (100, 200));
        assert_eq!(Page::new(0, 0).limit(), 1);

        let slice = Slice::from_rows(vec![1, 2, 3], Page::new(0, 2));
        assert_eq!(
            (slice.items.as_slice(), slice.has_next),
            (&[1, 2][..], true)
        );
        assert!(!Slice::from_rows(vec![1, 2], Page::new(0, 2)).has_next);
    }
}
