//! Rules that are functions.

use scafra::prelude::*;

#[derive(Clone, serde::Serialize)]
pub struct Document {
    owner: String,
    text: String,
}

fn can_edit(user: &CurrentUser, document: &Document) -> bool {
    user.has_role("editor") || user.name() == Some(&document.owner)
}

async fn is_robot(user: &CurrentUser) -> bool {
    user.name() == Some("robot")
}

#[service]
pub struct Documents {}

impl Documents {
    fn find(&self, id: u32) -> Document {
        let owner = if id == 1 { "ada" } else { "bob" };
        Document {
            owner: owner.to_owned(),
            text: String::new(),
        }
    }

    #[authorize(can_edit(document))]
    async fn write(&self, mut document: Document, text: String) -> Result<Document> {
        document.text = text;
        Ok(document)
    }

    #[authorize(is_robot.await)]
    async fn clean_up(&self) -> Result<u32, AccessDenied> {
        Ok(3)
    }
}

#[put("/documents/{id}")]
async fn write(
    documents: Arc<Documents>,
    Path(id): Path<u32>,
    text: String,
) -> Result<Json<Document>> {
    let document = documents.find(id);
    Ok(Json(documents.write(document, text).await?))
}

/// Anyone gets here, but the service has a rule of its own.
#[delete("/documents")]
#[public]
async fn clean_up(documents: Arc<Documents>) -> Result<String> {
    Ok(documents.clean_up().await?.to_string())
}

#[cfg(test)]
mod tests {
    use scafra::{test::TestApp, AccessDenied, CurrentUser};

    use super::Documents;

    #[scafra::test]
    async fn a_rule_sees_the_user_and_the_data(app: TestApp) {
        let write = |app: TestApp, id: u32| async move {
            let path = format!("/documents/{id}");
            app.put(&path).body("text").await.status.as_u16()
        };
        assert_eq!(write(app.clone(), 1).await, 401);
        assert_eq!(write(app.as_user("ada"), 1).await, 200);
        assert_eq!(write(app.as_user("ada"), 2).await, 403);
        assert_eq!(
            write(app.as_user("eve").with_roles(["editor"]), 2).await,
            200
        );
        app.delete("/documents").await.assert_status(401);
    }

    #[scafra::test]
    async fn a_rule_is_checked_without_a_request() {
        let documents = Documents::new();
        let denied = documents.clean_up().await;
        assert_eq!(denied, Err(AccessDenied::Unauthenticated));
        let denied = CurrentUser::new("ada").run(documents.clean_up()).await;
        assert_eq!(denied, Err(AccessDenied::Forbidden));
        let allowed = CurrentUser::new("robot").run(documents.clean_up()).await;
        assert_eq!(allowed, Ok(3));
    }
}
