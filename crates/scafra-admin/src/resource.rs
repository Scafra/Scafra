//! What the pages can show and change.

use std::{collections::BTreeSet, future::Future, marker::PhantomData, pin::Pin, sync::Arc};

use scafra::{
    data::{Crud, DataError, Entity, FieldRole, Page, Search, SearchError},
    web::openapi::schemars::{self, JsonSchema},
    AppError, FieldErrors, Validate,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::form::Field;

pub(crate) type Row = Map<String, Value>;

/// The resources on the administration pages, in the order of the menu.
#[derive(Clone, Default)]
pub struct Admin(pub(crate) Vec<Arc<dyn Table>>);

impl std::fmt::Debug for Admin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = self.0.iter().map(|table| &table.about().name);
        formatter.debug_list().entries(names).finish()
    }
}

impl Admin {
    /// No resources yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a resource.
    pub fn with<E: Entity>(mut self, resource: Resource<E>) -> Self {
        self.0.push(Arc::new(resource));
        self
    }

    pub(crate) fn find(&self, name: &str) -> Option<&Arc<dyn Table>> {
        self.0.iter().find(|table| table.about().name == name)
    }

    /// The first thing that cannot work, for the start of the application.
    pub(crate) fn problem(&self) -> Option<String> {
        let mut names = BTreeSet::new();
        self.0.iter().find_map(|table| {
            let about = table.about();
            let valid = !about.name.is_empty()
                && about
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                && !about.name.starts_with('-');
            if !valid {
                return Some(format!(
                    "the resource `{}` needs a name of small letters, digits and hyphens",
                    about.name
                ));
            }
            if !names.insert(&about.name) {
                return Some(format!("two resources are named `{}`", about.name));
            }
            table.problem()
        })
    }
}

/// Why the pages could not do what somebody asked for.
#[derive(Debug)]
#[non_exhaustive]
pub enum AdminError {
    /// The database refused it.
    Data(DataError),
    /// Something in the form is wrong.
    Fields(FieldErrors),
    /// An action could not be done. People see the text.
    Refused(String),
    /// The failure of an action, for the log.
    App(AppError),
}

impl From<DataError> for AdminError {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

impl From<AppError> for AdminError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl From<SearchError> for AdminError {
    fn from(error: SearchError) -> Self {
        Self::Refused(error.to_string())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct About {
    pub(crate) name: String,
    pub(crate) title: String,
    /// The table in the database, for links from other rows.
    pub(crate) table: &'static str,
    pub(crate) columns: Vec<String>,
    hidden: BTreeSet<String>,
    shown: BTreeSet<String>,
    pub(crate) visible_to: Vec<String>,
    /// `None` leaves it to `admin.role`.
    pub(crate) editable_by: Vec<String>,
    pub(crate) deletable_by: Option<Vec<String>>,
    pub(crate) can_create: bool,
    pub(crate) can_edit: bool,
    pub(crate) can_delete: bool,
    pub(crate) id: &'static str,
}

impl About {
    pub(crate) fn hides(&self, field: &str) -> bool {
        const SECRET: [&str; 4] = ["password", "secret", "token", "hash"];
        let name = field.to_ascii_lowercase();
        self.hidden.contains(field)
            || (SECRET.iter().any(|word| name.contains(word)) && !self.shown.contains(field))
    }
}

/// What the pages know about any resource.
#[scafra::data::async_trait]
pub(crate) trait Table: Send + Sync {
    fn about(&self) -> &About;
    fn fields(&self) -> &[Field];
    fn problem(&self) -> Option<String>;
    /// The names that can be searched and sorted.
    fn search(&self) -> Vec<&'static str>;
    fn actions(&self) -> Vec<(String, String)>;
    async fn count(&self) -> Result<i64, AdminError>;
    /// The rows, and whether there are more.
    async fn list(
        &self,
        query: &[(String, String)],
        page: Page,
    ) -> Result<(Vec<Row>, bool), AdminError>;
    async fn find(&self, id: &str) -> Result<Option<Row>, AdminError>;
    /// The new row with its id.
    async fn create(&self, values: Row) -> Result<Row, AdminError>;
    /// The row that is saved, with the names of the fields that changed.
    async fn update(&self, id: &str, values: Row, seen: &str) -> Result<Vec<String>, AdminError>;
    async fn delete(&self, id: &str) -> Result<bool, AdminError>;
    async fn act(&self, action: &str, id: &str) -> Result<Option<String>, AdminError>;
}

type Check<E> = Arc<dyn Fn(&E) -> Result<(), FieldErrors> + Send + Sync>;
type Act<E> = Arc<
    dyn Fn(E) -> Pin<Box<dyn Future<Output = Result<String, AdminError>> + Send>> + Send + Sync,
>;

struct Action<E> {
    name: String,
    title: String,
    run: Act<E>,
}

/// Reads a text that came with a request as the id of a row.
type ReadId<E> = fn(&str) -> Option<<E as Entity>::Id>;

/// One kind of row, with the repository that has them.
pub struct Resource<E: Entity> {
    about: About,
    fields: Vec<Field>,
    rows: Arc<dyn Rows<E>>,
    read_id: ReadId<E>,
    write: fn(&E) -> Result<Row, AdminError>,
    read: Option<fn(Row) -> Result<E, AdminError>>,
    check: Option<Check<E>>,
    actions: Vec<Action<E>>,
    entity: PhantomData<fn() -> E>,
}

/// `Crud` with the id as part of the entity, so that a repository of any trait
/// can be kept.
#[scafra::data::async_trait]
trait Rows<E: Entity>: Send + Sync {
    async fn count(&self) -> Result<i64, DataError>;
    async fn search(&self, search: &Search<E>) -> Result<(Vec<E>, bool), DataError>;
    async fn find(&self, id: &E::Id) -> Result<Option<E>, DataError>;
    async fn insert(&self, entity: E) -> Result<E, DataError>;
    async fn update(&self, entity: &E) -> Result<E, DataError>;
    async fn delete(&self, id: &E::Id) -> Result<bool, DataError>;
}

struct Repository<R: ?Sized>(Arc<R>);

#[scafra::data::async_trait]
impl<E, Id, R> Rows<E> for Repository<R>
where
    E: Entity<Id = Id>,
    Id: Send + Sync + 'static,
    R: Crud<E, Id> + ?Sized + 'static,
{
    async fn count(&self) -> Result<i64, DataError> {
        self.0.count().await
    }

    async fn search(&self, search: &Search<E>) -> Result<(Vec<E>, bool), DataError> {
        let slice = self.0.search(search).await?;
        Ok((slice.items, slice.has_next))
    }

    async fn find(&self, id: &Id) -> Result<Option<E>, DataError> {
        self.0.find(id).await
    }

    async fn insert(&self, entity: E) -> Result<E, DataError> {
        self.0.insert(entity).await
    }

    async fn update(&self, entity: &E) -> Result<E, DataError> {
        self.0.update(entity).await
    }

    async fn delete(&self, id: &Id) -> Result<bool, DataError> {
        self.0.delete(id).await
    }
}

fn write<E: Serialize>(entity: &E) -> Result<Row, AdminError> {
    match serde_json::to_value(entity) {
        Ok(Value::Object(row)) => Ok(row),
        Ok(_) => Err(AdminError::App(AppError::Internal(
            "the entity is not an object in JSON".to_owned(),
        ))),
        Err(error) => Err(AdminError::App(AppError::internal(error))),
    }
}

fn read<E: DeserializeOwned>(row: Row) -> Result<E, AdminError> {
    serde_json::from_value(Value::Object(row)).map_err(|error| {
        // The text can have the value in it, but the person has just written it.
        AdminError::Refused(format!("the row could not be read: {error}"))
    })
}

fn read_id<Id: DeserializeOwned>(text: &str) -> Option<Id> {
    serde_json::from_value(Value::String(text.to_owned()))
        .or_else(|_| serde_json::from_str(text))
        .ok()
}

/// `order_lines` and `orderLines` become `Order lines`.
pub(crate) fn words(name: &str) -> String {
    let mut words = String::new();
    for character in name.chars() {
        if matches!(character, '_' | '-') {
            words.push(' ');
        } else if character.is_uppercase() && !words.is_empty() {
            words.push(' ');
            words.extend(character.to_lowercase());
        } else if words.is_empty() {
            words.extend(character.to_uppercase());
        } else {
            words.push(character);
        }
    }
    words
}

/// What the person saw. When the row has changed since, the form is refused.
pub(crate) fn seen(row: &Row) -> String {
    let text = Value::Object(row.clone()).to_string();
    let digest = Sha256::digest(text.as_bytes());
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An entity can have a field that JSON does not show, or that is only written.
/// Saving what is left would change it.
fn missing_field<E: Entity>(row: &Row) -> Option<&'static str> {
    let mut names = E::FIELDS.iter().map(|field| field.name);
    names.find(|name| !row.contains_key(*name))
}

impl<E: Entity> Resource<E> {
    /// Rows that can be seen, made, changed and deleted. `name` is part of the
    /// address, such as `orders`.
    pub fn new<Id, R>(name: &str, repository: Arc<R>) -> Self
    where
        E: Entity<Id = Id> + Serialize + DeserializeOwned + JsonSchema,
        Id: DeserializeOwned + Send + Sync + 'static,
        R: Crud<E, Id> + ?Sized + 'static,
    {
        let mut resource = Self::view_only(name, repository);
        resource.read = Some(read::<E>);
        resource.about.can_create = true;
        resource.about.can_edit = true;
        resource.about.can_delete = true;
        resource
    }

    /// Rows that can only be seen, and used by an [`action`](Self::action).
    pub fn view_only<Id, R>(name: &str, repository: Arc<R>) -> Self
    where
        E: Entity<Id = Id> + Serialize + JsonSchema,
        Id: DeserializeOwned + Send + Sync + 'static,
        R: Crud<E, Id> + ?Sized + 'static,
    {
        let schema = schemars::schema_for!(E);
        let fields = Field::all(E::FIELDS, schema.as_value());
        let id = E::FIELDS
            .iter()
            .find(|field| matches!(field.role, FieldRole::Id | FieldRole::AssignedId))
            .map_or("", |field| field.name);
        Self {
            about: About {
                name: name.to_owned(),
                title: words(name),
                table: E::TABLE,
                columns: Vec::new(),
                hidden: BTreeSet::new(),
                shown: BTreeSet::new(),
                visible_to: Vec::new(),
                editable_by: Vec::new(),
                deletable_by: None,
                can_create: false,
                can_edit: false,
                can_delete: false,
                id,
            },
            fields,
            rows: Arc::new(Repository(repository)),
            read_id: read_id::<Id>,
            write: write::<E>,
            read: None,
            check: None,
            actions: Vec::new(),
            entity: PhantomData,
        }
    }

    /// What people call the rows.
    pub fn title(mut self, title: &str) -> Self {
        title.clone_into(&mut self.about.title);
        self
    }

    /// The columns of the list, by their names in JSON. Otherwise the first
    /// eight.
    pub fn columns<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.about.columns = names.into_iter().map(Into::into).collect();
        self
    }

    /// Never shows these fields.
    pub fn hide<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.about.hidden.extend(names.into_iter().map(Into::into));
        self
    }

    /// Shows a field although its name looks like that of a secret.
    pub fn show<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.about.shown.extend(names.into_iter().map(Into::into));
        self
    }

    /// Checks the rules in `#[validate]` before a row is saved.
    pub fn validated(mut self) -> Self
    where
        E: Validate,
    {
        self.check = Some(Arc::new(|entity: &E| entity.validate()));
        self
    }

    /// Checks a row before it is saved, with a function of your own.
    pub fn checked_by(
        mut self,
        check: impl Fn(&E) -> Result<(), FieldErrors> + Send + Sync + 'static,
    ) -> Self {
        self.check = Some(Arc::new(check));
        self
    }

    /// People with one of these roles see the rows too.
    pub fn visible_to<S: Into<String>>(mut self, roles: impl IntoIterator<Item = S>) -> Self {
        self.about.visible_to = roles.into_iter().map(Into::into).collect();
        self
    }

    /// People with one of these roles see and change the rows too, and do what
    /// the buttons say.
    pub fn editable_by<S: Into<String>>(mut self, roles: impl IntoIterator<Item = S>) -> Self {
        self.about.editable_by = roles.into_iter().map(Into::into).collect();
        self
    }

    /// Only people with one of these roles delete rows. Otherwise it is
    /// everyone who changes them.
    pub fn deletable_by<S: Into<String>>(mut self, roles: impl IntoIterator<Item = S>) -> Self {
        self.about.deletable_by = Some(roles.into_iter().map(Into::into).collect());
        self
    }

    /// Nobody makes rows here.
    pub fn without_create(mut self) -> Self {
        self.about.can_create = false;
        self
    }

    /// Nobody deletes rows here.
    pub fn without_delete(mut self) -> Self {
        self.about.can_delete = false;
        self
    }

    /// A button on the page of a row. `run` gets the row as it is now, and
    /// answers with a text for the person:
    ///
    /// ```ignore
    /// .action("refund", "Refund", move |order: Order| {
    ///     let payments = payments.clone();
    ///     async move {
    ///         payments.refund(&order).await?;
    ///         Ok::<_, AppError>(format!("Order {} is paid back", order.id))
    ///     }
    /// })
    /// ```
    pub fn action<F, Fut, S, X>(mut self, name: &str, title: &str, run: F) -> Self
    where
        F: Fn(E) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<S, X>> + Send + 'static,
        S: Into<String>,
        X: Into<AdminError>,
    {
        self.actions.push(Action {
            name: name.to_owned(),
            title: title.to_owned(),
            run: Arc::new(move |entity| {
                let work = run(entity);
                Box::pin(async move { work.await.map(Into::into).map_err(Into::into) })
            }),
        });
        self
    }

    async fn row(&self, id: &str) -> Result<Option<E>, AdminError> {
        match (self.read_id)(id) {
            Some(id) => Ok(self.rows.find(&id).await?),
            None => Ok(None),
        }
    }

    fn accept(&self, row: Row) -> Result<E, AdminError> {
        let read = self
            .read
            .ok_or_else(|| AdminError::Refused("these rows can only be seen".to_owned()))?;
        let entity = read(row)?;
        if let Some(check) = &self.check {
            check(&entity).map_err(AdminError::Fields)?;
        }
        Ok(entity)
    }
}

#[scafra::data::async_trait]
impl<E: Entity> Table for Resource<E> {
    fn about(&self) -> &About {
        &self.about
    }

    fn fields(&self) -> &[Field] {
        &self.fields
    }

    fn problem(&self) -> Option<String> {
        let about = &self.about;
        if about.id.is_empty() {
            return Some(format!(
                "the resource `{}` needs an entity with `#[derive(Entity)]`",
                about.name
            ));
        }
        let known = |name: &&String| !E::FIELDS.iter().any(|field| field.name == **name);
        let named = about
            .columns
            .iter()
            .chain(&about.hidden)
            .chain(&about.shown);
        let mut named = named.filter(known);
        named.next().map(|name| {
            let names = E::FIELDS.iter().map(|field| format!("`{}`", field.name));
            format!(
                "the resource `{}` has no field `{name}`; the fields are {}",
                about.name,
                names.collect::<Vec<_>>().join(", ")
            )
        })
    }

    fn search(&self) -> Vec<&'static str> {
        let names = E::SEARCH.iter().map(|column| column.name);
        names.filter(|name| !self.about.hides(name)).collect()
    }

    fn actions(&self) -> Vec<(String, String)> {
        let actions = self.actions.iter();
        actions
            .map(|action| (action.name.clone(), action.title.clone()))
            .collect()
    }

    async fn count(&self) -> Result<i64, AdminError> {
        Ok(self.rows.count().await?)
    }

    async fn list(
        &self,
        query: &[(String, String)],
        page: Page,
    ) -> Result<(Vec<Row>, bool), AdminError> {
        let given = query
            .iter()
            .map(|(name, value)| (name.as_str().into(), value.as_str().into()));
        let search = Search::<E>::read(given)?.with_page(page);
        let (rows, more) = self.rows.search(&search).await?;
        let rows = rows.iter().map(self.write).collect::<Result<_, _>>()?;
        Ok((rows, more))
    }

    async fn find(&self, id: &str) -> Result<Option<Row>, AdminError> {
        let row = self.row(id).await?;
        row.as_ref().map(self.write).transpose()
    }

    async fn create(&self, mut values: Row) -> Result<Row, AdminError> {
        for field in &self.fields {
            if !values.contains_key(&field.name) {
                values.insert(field.name.clone(), field.empty.clone());
            }
        }
        let entity = self.accept(values)?;
        let saved = self.rows.insert(entity).await?;
        (self.write)(&saved)
    }

    async fn update(&self, id: &str, values: Row, seen: &str) -> Result<Vec<String>, AdminError> {
        let row = self.row(id).await?.ok_or(DataError::NotFound)?;
        let mut row = (self.write)(&row)?;
        if let Some(name) = missing_field::<E>(&row) {
            return Err(AdminError::Refused(format!(
                "rows cannot be changed here, because `{name}` is not part of their JSON"
            )));
        }
        if self::seen(&row) != seen {
            return Err(DataError::Stale.into());
        }
        let mut changed = Vec::new();
        for (name, value) in values {
            if row.get(&name) != Some(&value) {
                row.insert(name.clone(), value);
                changed.push(name);
            }
        }
        if !changed.is_empty() {
            let entity = self.accept(row)?;
            self.rows.update(&entity).await?;
        }
        Ok(changed)
    }

    async fn delete(&self, id: &str) -> Result<bool, AdminError> {
        match (self.read_id)(id) {
            Some(id) => Ok(self.rows.delete(&id).await?),
            None => Ok(false),
        }
    }

    async fn act(&self, action: &str, id: &str) -> Result<Option<String>, AdminError> {
        let Some(action) = self.actions.iter().find(|known| known.name == action) else {
            return Ok(None);
        };
        let row = self.row(id).await?.ok_or(DataError::NotFound)?;
        (action.run)(row).await.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_words() {
        assert_eq!(words("order_lines"), "Order lines");
        assert_eq!(words("createdAt"), "Created at");
        assert_eq!(words("order-lines"), "Order lines");
    }
}
