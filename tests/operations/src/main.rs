use scafra::prelude::*;
use scafra_client::{http_client, ClientError};
use scafra_messaging::{on_message, Message, Messages};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Entity, Serialize, Deserialize)]
#[entity(table = "notes")]
pub struct Note {
    #[id]
    pub id: i64,
    pub text: String,
}

#[repository]
pub trait Notes: Crud<Note, i64> {}

#[service]
pub struct Notebook {
    notes: Arc<dyn Notes>,
}

impl Notebook {
    #[tracing::instrument(skip(self))]
    async fn read(&self) -> Result<Vec<Note>> {
        tracing::info!("reading notes");
        Ok(self.notes.list(Page::default()).await?.items)
    }
}

/// Labels are types, so there is never a new series for each customer.
#[derive(Labels)]
enum Channel {
    FrontDesk,
    Web,
}

#[derive(Labels)]
struct Sale {
    channel: Channel,
    member: bool,
}

#[service]
pub struct Till {
    meter: Meter,
}

impl Till {
    #[timed]
    #[counted("till.sales")]
    async fn sell(&self, amount: u64) -> Result<u64> {
        if amount == 0 {
            return Err(AppError::NotFound);
        }
        let sales = self.meter.counter::<Sale>("till.amount", "What was sold.");
        let channel = if amount > 10 {
            Channel::FrontDesk
        } else {
            Channel::Web
        };
        let member = false;
        sales.add(amount, Sale { channel, member });
        Ok(round(amount))
    }
}

#[timed("till.round.duration")]
fn round(amount: u64) -> u64 {
    amount.next_multiple_of(5)
}

#[post("/sales/{amount}")]
#[public]
async fn sell(till: Arc<Till>, Path(amount): Path<u64>) -> Result<String> {
    Ok(till.sell(amount).await?.to_string())
}

/// Chosen by the configuration.
pub trait Archive: Send + Sync {
    fn place(&self) -> &'static str;
}

#[service(when = "notes.archive = disk")]
pub struct Disk {}

#[service(when = "notes.archive = nowhere")]
pub struct Nowhere {}

impl Archive for Disk {
    fn place(&self) -> &'static str {
        "disk"
    }
}

impl Archive for Nowhere {
    fn place(&self) -> &'static str {
        "nowhere"
    }
}

#[get("/archive")]
#[public]
async fn archive(archive: Arc<dyn Archive>) -> &'static str {
    archive.place()
}

#[get("/notes")]
#[public]
async fn notes(notebook: Arc<Notebook>) -> Result<Json<Vec<Note>>> {
    Ok(Json(notebook.read().await?))
}

/// The mistake that the Dev UI finds.
#[get("/one-by-one")]
#[public]
async fn one_by_one(notes: Arc<dyn Notes>) -> Result<String> {
    for id in 0..6 {
        notes.find(&id).await?;
    }
    Ok(String::new())
}

#[get("/broken")]
#[public]
async fn broken(db: Db) -> Result<String> {
    db.statement("select nothing from nowhere")
        .execute()
        .await?;
    Ok(String::new())
}

#[scheduled(cron = "0 3 1 1 *")]
async fn count(notes: Arc<dyn Notes>) -> Result<()> {
    notes.count().await?;
    Ok(())
}

#[post("/count")]
#[public]
async fn count_now(jobs: Jobs) -> Result<NoContent> {
    jobs.run("count").await.map_err(AppError::internal)?;
    Ok(NoContent)
}

/// The application calls itself, and then leaves work behind.
#[http_client("notebook", url = "http://127.0.0.1:1")]
pub trait Others {
    #[get("/notes")]
    async fn all(&self) -> Result<Json<Vec<Note>>, ClientError>;

    #[get("/books")]
    async fn books(&self) -> Result<String, ClientError>;
}

/// For other services, which say who they are with a certificate.
#[get("/books")]
#[public]
async fn books(caller: Option<CurrentUser>) -> Result<String> {
    let known = caller.filter(|caller| caller.has_role("bookkeeper"));
    let known = known.ok_or(AppError::Forbidden)?;
    Ok(known.name().unwrap_or_default().to_owned())
}

/// Reads the books as this service.
#[get("/far-books")]
#[public]
async fn far_books(others: Arc<dyn Others>) -> Result<String> {
    Ok(others.books().await?)
}

#[get("/names")]
#[public]
async fn names(certificate: Option<ClientCertificate>) -> String {
    certificate.map_or_else(String::new, |shown| shown.names().join(" "))
}

#[derive(Serialize, Deserialize, Message)]
#[message("notes.read")]
pub struct NotesRead {
    pub count: usize,
}

#[derive(Serialize, Deserialize)]
pub struct Tidy {
    pub count: usize,
}

#[get("/far")]
#[public]
async fn far(others: Arc<dyn Others>, messages: Messages) -> Result<String> {
    let count = others.all().await?.len();
    messages.send(&NotesRead { count }).await?;
    Ok(count.to_string())
}

#[on_message]
async fn after_reading(read: &NotesRead, queue: JobQueue) -> Result<(), DataError> {
    let count = read.count;
    queue.add(&Tidy { count }).await.map(drop)
}

#[job]
async fn tidy(_work: &Tidy, notes: Arc<dyn Notes>) -> Result<(), DataError> {
    notes.count().await.map(drop)
}

/// Changes while the application runs.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "desk")]
#[serde(default)]
pub struct DeskSettings {
    /// How many people work at the desk.
    #[validate(range(min = 1, max = 9))]
    pub people: u32,
}

impl Default for DeskSettings {
    fn default() -> Self {
        Self { people: 1 }
    }
}

#[get("/desk")]
#[public]
async fn desk(desk: LiveSettings<DeskSettings>) -> String {
    desk.now().people.to_string()
}

#[scafra::main]
async fn main() {}
