//! Related rows are read when the application asks for them, all at once.

use std::{collections::HashMap, hash::Hash};

use async_trait::async_trait;

use crate::{
    crud::operations::in_list,
    driver::Driver,
    entity::{BelongsTo, Entity, Stored},
    DataError, Db,
};

/// Reads the children of many parents with one query.
///
/// Add it to a trait with `#[repository]`. `C` needs a field with
/// `#[belongs_to(P)]`:
///
/// ```ignore
/// #[repository]
/// trait Lines: Crud<Line, LineId> + ChildrenOf<Order, Line> {}
///
/// let orders = self.orders.list(page).await?.items;
/// let mut lines = self.lines.children_of(&orders).await?;
/// for order in orders {
///     let lines: Vec<Line> = lines.take(order.id());
/// }
/// ```
#[async_trait]
pub trait ChildrenOf<P: Entity, C: BelongsTo<P>>: Send + Sync {
    /// Loads the children of all these rows with one query.
    async fn children_of(&self, parents: &[P]) -> Result<Children<P::Id, C>, DataError>
    where
        P::Id: Clone + Eq + Hash;
}

/// Rows by the id of their parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Children<Id: Eq + Hash, C>(HashMap<Id, Vec<C>>);

impl<Id: Eq + Hash, C> Children<Id, C> {
    /// Groups rows that were found in another way, for example in a fake.
    pub fn new(rows: impl IntoIterator<Item = (Id, C)>) -> Self {
        let mut children = HashMap::<Id, Vec<C>>::new();
        for (parent, child) in rows {
            children.entry(parent).or_default().push(child);
        }
        Self(children)
    }

    /// The children of one parent. Empty when there are none.
    pub fn of(&self, parent: &Id) -> &[C] {
        self.0.get(parent).map_or(&[], Vec::as_slice)
    }

    /// Moves the children of one parent out.
    pub fn take(&mut self, parent: &Id) -> Vec<C> {
        self.0.remove(parent).unwrap_or_default()
    }

    /// Whether none of them has children.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[doc(hidden)]
pub async fn children_of<P, C, D>(
    db: &Db<D>,
    parents: &[P],
) -> Result<Children<P::Id, C>, DataError>
where
    D: Driver,
    P: Stored<D>,
    P::Id: Clone + Eq + Hash,
    C: BelongsTo<P> + Stored<D>,
{
    let ids = parents.iter().map(Entity::id).collect::<Vec<_>>();
    let rows = in_list::<C, D, &P::Id>(
        db,
        C::statements(),
        &D::DIALECT.quote(C::COLUMN),
        &ids,
        |id, arguments| P::bind_id(id, arguments),
    )
    .await?;
    Ok(Children::new(
        rows.into_iter()
            .map(|row| (BelongsTo::<P>::parent_id(&row).clone(), row)),
    ))
}
