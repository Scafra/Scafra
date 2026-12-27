#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! Mail through an SMTP server.
//!
//! ```yaml
//! mail:
//!   from: Shop <shop@example.com>
//!   # Set SCAFRA_MAIL_URL in production, for example
//!   # smtp://user:password@smtp.example.com:587
//! ```
//!
//! ```ignore
//! let page = WelcomeMail { name: &user.name, link: &link };
//! mailer.send(Mail::to(&user.email).subject("Welcome").html(page)).await?;
//! ```
//!
//! `html` takes everything that can be written as text, such as a template of
//! `scafra-views`. The version for readers without HTML is made from it, unless
//! you give your own with `text`.
//!
//! Without an address, mail is kept and not sent: the Dev UI shows it, and a
//! test finds it in the [`Outbox`]. An application for production does not
//! start then.
//!
//! The connection is encrypted. `?tls=none` in the address turns that off for a
//! server on the same computer.

mod letter;
mod plain;

use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lettre::{
    message::Mailbox, transport::smtp::client::Tls, AsyncSmtpTransport, AsyncTransport,
    Tokio1Executor,
};
use scafra::{extension::Extension, foundation::metrics::Counter, prelude::*, reports::Report};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub use letter::Mail;

/// The section `mail` of the configuration.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[config(prefix = "mail")]
#[serde(default)]
pub struct MailSettings {
    /// `smtp://user:password@host:587`, or `smtps://` for a server that is
    /// encrypted from the first byte.
    pub url: Option<Secret>,
    /// The sender of mail that does not name one, such as
    /// `Shop <shop@example.com>`.
    pub from: Option<String>,
    /// How long to wait for the server.
    pub timeout_seconds: u64,
}

impl Default for MailSettings {
    fn default() -> Self {
        Self {
            url: None,
            from: None,
            timeout_seconds: 15,
        }
    }
}

/// Why a mail was not sent. The text has no address and no content.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MailError {
    /// There is no server in the configuration, and the profile is for
    /// production.
    #[error("set `mail.url`, for example with the environment variable SCAFRA_MAIL_URL")]
    NoServer,
    /// `mail.url` is not an address.
    #[error("`mail.url` must look like `smtp://user:password@host:587`")]
    Url,
    /// `mail.from` is not an address.
    #[error("`mail.from` must look like `Shop <shop@example.com>`")]
    From,
    /// Neither the mail nor the configuration says who sends it.
    #[error("the mail has no sender; set `mail.from`")]
    NoSender,
    /// An address is not valid.
    #[error("the {0} is not a mail address")]
    Address(&'static str),
    /// The mail has no text, or a header that cannot be sent.
    #[error("the mail could not be written: {0}")]
    Content(&'static str),
    /// The server refused the mail, or does not answer.
    #[error("the mail server did not take the mail")]
    Server(#[source] lettre::transport::smtp::Error),
}

impl MailError {
    /// Whether the same mail can work later. A wrong address never does.
    pub fn is_temporary(&self) -> bool {
        matches!(self, Self::Server(error) if !error.is_permanent())
    }
}

#[cfg(feature = "web")]
impl From<MailError> for scafra::AppError {
    fn from(error: MailError) -> Self {
        Self::internal(error)
    }
}

type Smtp = AsyncSmtpTransport<Tokio1Executor>;

/// Sends mail. Clones share the connections.
#[derive(Clone)]
pub struct Mailer(Arc<State>);

struct State {
    server: Option<Smtp>,
    from: Option<Mailbox>,
    outbox: Option<Outbox>,
    sent: Option<Counter>,
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Mailer")
            .field("sends", &self.0.server.is_some())
            .finish_non_exhaustive()
    }
}

impl Mailer {
    /// Sends mail to a server without an application.
    pub fn connect(settings: &MailSettings) -> Result<Self, MailError> {
        let url = settings.url.as_ref().ok_or(MailError::NoServer)?;
        Self::new(Some(server(url.expose(), settings)?), settings, None, None)
    }

    fn new(
        server: Option<Smtp>,
        settings: &MailSettings,
        outbox: Option<Outbox>,
        sent: Option<Counter>,
    ) -> Result<Self, MailError> {
        let from = settings.from.as_deref().map(str::parse).transpose();
        Ok(Self(Arc::new(State {
            server,
            from: from.map_err(|_| MailError::From)?,
            outbox,
            sent,
        })))
    }

    /// Resolves when the server has taken the mail, which says nothing about
    /// whether it arrives.
    ///
    /// Send it after the transaction, for example in a function with
    /// `#[on_event(after_commit)]`. Otherwise a person can get mail about
    /// something that was undone.
    pub async fn send(&self, mail: Mail) -> Result<(), MailError> {
        let outcome = self.deliver(mail).await;
        if let Some(sent) = &self.0.sent {
            let outcome = if outcome.is_ok() { "ok" } else { "error" };
            sent.add(1, &[("outcome", outcome)]);
        }
        outcome
    }

    async fn deliver(&self, mail: Mail) -> Result<(), MailError> {
        let (message, kept) = mail.write(self.0.from.as_ref())?;
        if let Some(server) = &self.0.server {
            server.send(message).await.map_err(MailError::Server)?;
        }
        if let Some(outbox) = &self.0.outbox {
            outbox.keep(kept);
        }
        Ok(())
    }
}

/// `tls=none` is only for a server that is right here.
fn server(url: &str, settings: &MailSettings) -> Result<Smtp, MailError> {
    let (address, open) = match url.split_once("?tls=none") {
        Some((address, "")) => (address.to_owned(), true),
        Some(_) => return Err(MailError::Url),
        // STARTTLS is asked for, and nothing is sent without it.
        None if url.starts_with("smtp://") && !url.contains('?') => {
            (format!("{url}?tls=required"), false)
        }
        None => (url.to_owned(), false),
    };
    let builder = Smtp::from_url(&address).map_err(|_| MailError::Url)?;
    let builder = if open {
        builder.tls(Tls::None)
    } else {
        builder
    };
    Ok(builder
        .timeout(Some(Duration::from_secs(settings.timeout_seconds.max(1))))
        .build())
}

/// Mail that was kept while the application is developed or tested.
///
/// ```ignore
/// let mail = app.shared::<Outbox>().last_to("ada@example.com").unwrap();
/// assert!(mail.text.contains("https://"));
/// ```
#[derive(Clone, Default)]
pub struct Outbox(Arc<Mutex<VecDeque<KeptMail>>>);

/// One mail as it was sent.
#[derive(Debug, Clone, Serialize)]
pub struct KeptMail {
    /// Seconds since 1970.
    pub at: u64,
    /// Who sent it.
    pub from: String,
    /// Who gets it.
    pub to: Vec<String>,
    /// What it is about.
    pub subject: String,
    /// The plain text.
    pub text: String,
    /// The HTML.
    pub html: Option<String>,
    /// The names of the files.
    pub attachments: Vec<String>,
}

impl Outbox {
    const LENGTH: usize = 100;

    fn keep(&self, mail: KeptMail) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() == Self::LENGTH {
            all.pop_front();
        }
        all.push_back(mail);
    }

    /// The oldest first.
    pub fn all(&self) -> Vec<KeptMail> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().cloned().collect()
    }

    /// The newest mail to this address.
    pub fn last_to(&self, address: &str) -> Option<KeptMail> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter()
            .rev()
            .find(|mail| mail.to.iter().any(|to| to.contains(address)))
            .cloned()
    }

    /// Forgets every mail.
    pub fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

impl KeptMail {
    /// The first web address in the text, for tests that follow a link.
    pub fn link(&self) -> Option<&str> {
        let start = self.text.find("https://").or(self.text.find("http://"))?;
        self.text[start..].split_whitespace().next()
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Used unless the application provides its own.
#[provides(default)]
pub fn mailer(settings: Settings<MailSettings>, extension: Extension) -> Result<Mailer, MailError> {
    // A test never sends mail, whatever the settings are.
    let url = settings.url.as_ref().filter(|_| !extension.is_test());
    let server = match url {
        Some(url) => Some(server(url.expose(), &settings)?),
        None if extension.is_production() => return Err(MailError::NoServer),
        None => None,
    };
    let outbox = (!extension.is_production()).then(Outbox::default);
    if let Some(outbox) = &outbox {
        extension.share(outbox.clone());
        extension.report(report(outbox, server.is_none()));
    }
    let sent = extension
        .metrics()
        .counter("scafra.mail.sent", "Mail that was sent, by outcome.");
    Mailer::new(server, &settings, outbox, Some(sent))
}

/// The page in the Dev UI. The content of mail never leaves the computer.
fn report(outbox: &Outbox, kept: bool) -> Report {
    let (read, cleared) = (outbox.clone(), outbox.clone());
    let title = if kept { "Mail (not sent)" } else { "Mail" };
    Report::new("mail", title, move || {
        let mut all = read.all();
        all.reverse();
        async move { json!(all) }
    })
    .action("clear", "Remove all", move |_| {
        cleared.clear();
        async { Ok(json!({})) }
    })
    .only_for_development()
}

scafra::module!();

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;

    /// Takes one mail, and returns every line that was sent.
    async fn small_server(listener: TcpListener) -> Vec<String> {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut heard = Vec::new();
        let mut in_content = false;
        write.write_all(b"220 test\r\n").await.unwrap();
        while let Some(line) = lines.next_line().await.unwrap() {
            let answer: &[u8] = match (in_content, line.as_str()) {
                (true, ".") => {
                    heard.push(line);
                    write.write_all(b"250 taken\r\n").await.unwrap();
                    return heard;
                }
                (true, _) => b"",
                (false, "DATA") => {
                    in_content = true;
                    b"354 go on\r\n"
                }
                _ => b"250 test\r\n",
            };
            heard.push(line);
            write.write_all(answer).await.unwrap();
        }
        heard
    }

    fn settings(url: String) -> MailSettings {
        MailSettings {
            url: Some(Secret::new(url)),
            from: Some("Shop <shop@example.com>".to_owned()),
            timeout_seconds: 5,
        }
    }

    #[tokio::test]
    async fn a_mail_reaches_the_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(small_server(listener));
        let mailer = Mailer::connect(&settings(format!("smtp://{address}?tls=none"))).unwrap();
        let mail = Mail::to("ada@example.com")
            .subject("Hello")
            .text("It works");
        mailer.send(mail).await.unwrap();
        let heard = server.await.unwrap();
        for part in [
            "MAIL FROM:<shop@example.com>",
            "RCPT TO:<ada@example.com>",
            "Subject: Hello",
            "It works",
        ] {
            assert!(heard.iter().any(|line| line.starts_with(part)), "{heard:?}");
        }
    }

    #[tokio::test]
    async fn a_mail_is_not_sent_without_encryption_unless_it_is_asked_for() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(small_server(listener));
        let mailer = Mailer::connect(&settings(format!("smtp://{address}"))).unwrap();
        let error = mailer
            .send(Mail::to("ada@example.com").text("x"))
            .await
            .unwrap_err();
        assert!(matches!(error, MailError::Server(_)));
        assert!(!error.to_string().contains("ada"));
        let heard = server.await.unwrap();
        assert!(
            !heard.iter().any(|line| line.starts_with("MAIL")),
            "{heard:?}"
        );
    }
}
