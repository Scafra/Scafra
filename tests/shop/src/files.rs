//! Large files that are never held in memory.

use std::path::PathBuf;

use scafra::prelude::*;

#[derive(Debug, serde::Serialize, serde::Deserialize, Config)]
#[config(prefix = "app.files")]
#[serde(default)]
pub struct Files {
    pub directory: String,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            directory: "target/files".to_owned(),
        }
    }
}

impl Files {
    fn path(&self, id: u32) -> PathBuf {
        PathBuf::from(&self.directory).join(format!("{id}.bin"))
    }
}

#[put("/files/{id}")]
#[limits(body = "2GB", timeout = "5m")]
async fn receive(
    files: Settings<Files>,
    Path(id): Path<u32>,
    upload: Upload,
) -> Result<Json<u64>, AppError> {
    std::fs::create_dir_all(&files.directory).map_err(AppError::internal)?;
    Ok(Json(upload.save(files.path(id)).await?))
}

#[get("/files/{id}")]
async fn send(files: Settings<Files>, Path(id): Path<u32>) -> Result<Download, AppError> {
    Ok(Download::file(files.path(id)).await?.name("Billede æ.bin"))
}

/// A form with a title and one file.
#[post("/pictures")]
#[limits(body = "10KB")]
async fn picture(files: Settings<Files>, mut form: Multipart) -> Result<Json<String>, AppError> {
    std::fs::create_dir_all(&files.directory).map_err(AppError::internal)?;
    let (mut title, mut size) = (String::new(), 0);
    while let Some(part) = form.next().await? {
        match part.name() {
            "title" => title = part.text().await?,
            "file" => size = part.save(files.path(0)).await?,
            _ => {}
        }
    }
    Ok(Json(format!("{title}: {size}")))
}
