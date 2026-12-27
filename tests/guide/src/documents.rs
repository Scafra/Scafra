use scafra::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub owner: String,
    pub text: String,
}

#[service]
pub struct Documents;

// [authorize]
fn can_edit(user: &CurrentUser, document: &Document) -> bool {
    user.has_role("editor") || user.name() == Some(&document.owner)
}

impl Documents {
    #[authorize(can_edit(document))]
    pub async fn write(&self, document: Document, text: String) -> Result<Document> {
        Ok(Document { text, ..document })
    }
}
// [/authorize]
