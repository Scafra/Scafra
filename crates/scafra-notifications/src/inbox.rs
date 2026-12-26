//! What users have not read yet.

use scafra::{
    data::{Driver, Fields},
    prelude::*,
};
use serde::Serialize;

use crate::{Notifications, Recipient};

/// For every database. A user without a tenant has an empty one.
pub(crate) const TABLE: &str = "create table if not exists scafra_notifications (
    id varchar(36) not null primary key,
    user_name varchar(200) not null,
    tenant varchar(63) not null,
    name varchar(200) not null,
    data text not null,
    created bigint not null,
    read_at bigint
);
create index scafra_notifications_user on scafra_notifications (user_name, tenant, created)";

/// Of `Notification::NAME`, with its value.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredNotification {
    /// Finds the notification again.
    pub id: String,
    /// What kind of notification it is.
    pub name: String,
    /// What the page needs to show it.
    pub data: serde_json::Value,
    /// Milliseconds since 1970.
    pub created: i64,
    /// When it was read, in seconds since 1970.
    pub read: Option<i64>,
}

fn stored<D: Driver>(row: &Fields<D>) -> Result<StoredNotification, DataError> {
    let data = serde_json::from_str(&row.text("data")?);
    Ok(StoredNotification {
        id: row.text("id")?,
        name: row.text("name")?,
        data: data.map_err(|error| DataError::Other(error.into()))?,
        created: row.integer("created")?,
        read: row.optional_integer("read_at")?,
    })
}

fn name(user: &CurrentUser) -> Result<&str, DataError> {
    user.name()
        .ok_or(DataError::Unsupported("an inbox needs a user with a name"))
}

fn tenant(user: &CurrentUser) -> &str {
    user.tenant().unwrap_or_default()
}

impl<D: Driver> Notifications<D> {
    pub(crate) async fn keep(
        &self,
        id: &str,
        to: &Recipient,
        kind: &str,
        data: &serde_json::Value,
    ) -> Result<(), DataError> {
        self.database
            .statement(
                "insert into scafra_notifications \
                 (id, user_name, tenant, name, data, created) values (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(name(&to.user)?)
            .bind(tenant(&to.user))
            .bind(kind)
            .bind(data.to_string())
            .bind(self.clock.unix_millis())
            .execute()
            .await?;
        Ok(())
    }

    /// The newest notifications of the user, read or not.
    pub async fn inbox(
        &self,
        user: &CurrentUser,
        limit: u32,
    ) -> Result<Vec<StoredNotification>, DataError> {
        let rows = self
            .database
            .statement(
                "select id, name, data, created, read_at from scafra_notifications \
                 where user_name = ? and tenant = ? order by created desc, id limit ?",
            )
            .bind(name(user)?)
            .bind(tenant(user))
            .bind(i64::from(limit))
            .fetch_all()
            .await?;
        rows.iter().map(stored).collect()
    }

    /// How many the user has not read.
    pub async fn unread(&self, user: &CurrentUser) -> Result<i64, DataError> {
        let row = self
            .database
            .statement(
                "select count(*) as unread from scafra_notifications \
                 where user_name = ? and tenant = ? and read_at is null",
            )
            .bind(name(user)?)
            .bind(tenant(user))
            .fetch_optional()
            .await?;
        row.map_or(Ok(0), |row| row.integer("unread"))
    }

    /// `NotFound` when the user has no such notification.
    pub async fn mark_read(&self, user: &CurrentUser, id: &str) -> Result<(), DataError> {
        let changed = self
            .database
            .statement(
                "update scafra_notifications set read_at = coalesce(read_at, ?) \
                 where id = ? and user_name = ? and tenant = ?",
            )
            .bind(self.clock.unix_millis())
            .bind(id)
            .bind(name(user)?)
            .bind(tenant(user))
            .execute()
            .await?;
        if changed == 0 && !self.has(user, id).await? {
            return Err(DataError::NotFound);
        }
        Ok(())
    }

    /// MySQL counts only the rows that got another value.
    async fn has(&self, user: &CurrentUser, id: &str) -> Result<bool, DataError> {
        let row = self
            .database
            .statement(
                "select id from scafra_notifications \
                 where id = ? and user_name = ? and tenant = ?",
            )
            .bind(id)
            .bind(name(user)?)
            .bind(tenant(user))
            .fetch_optional()
            .await?;
        Ok(row.is_some())
    }

    /// Marks everything as read, and says how many there were.
    pub async fn mark_all_read(&self, user: &CurrentUser) -> Result<u64, DataError> {
        self.database
            .statement(
                "update scafra_notifications set read_at = ? \
                 where user_name = ? and tenant = ? and read_at is null",
            )
            .bind(self.clock.unix_millis())
            .bind(name(user)?)
            .bind(tenant(user))
            .execute()
            .await
    }

    /// Removes what is older, such as in a job each night.
    pub async fn remove_older_than(&self, age: std::time::Duration) -> Result<u64, DataError> {
        let age = i64::try_from(age.as_millis()).unwrap_or(i64::MAX);
        self.database
            .statement("delete from scafra_notifications where created < ?")
            .bind(self.clock.unix_millis().saturating_sub(age))
            .execute()
            .await
    }
}
