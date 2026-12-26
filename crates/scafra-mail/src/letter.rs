use std::fmt::{Display, Write as _};

use lettre::{
    message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart},
    Message,
};

use crate::{now, plain::plain_text, KeptMail, MailError};

/// A mail that is being written. Mistakes are reported when it is sent.
///
/// It can be saved, such as in a job that sends it later.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Mail {
    from: Option<String>,
    to: Vec<String>,
    copies: Vec<String>,
    hidden: Vec<String>,
    reply_to: Option<String>,
    subject: String,
    text: Option<String>,
    html: Option<String>,
    files: Vec<(String, String, Vec<u8>)>,
    broken: bool,
}

/// A template can fail, and `to_string` would end the task.
fn written(content: impl Display) -> Option<String> {
    let mut text = String::new();
    write!(text, "{content}").ok().map(|()| text)
}

fn address(text: &str, place: &'static str) -> Result<Mailbox, MailError> {
    text.parse().map_err(|_| MailError::Address(place))
}

impl Mail {
    /// `ada@example.com`, or `Ada <ada@example.com>`.
    pub fn to(address: impl Into<String>) -> Self {
        Self {
            to: vec![address.into()],
            ..Self::default()
        }
    }

    /// One more recipient, whom the others can see.
    pub fn and_to(mut self, address: impl Into<String>) -> Self {
        self.to.push(address.into());
        self
    }

    /// Sends a copy to this address. Everyone can see it.
    pub fn copy_to(mut self, address: impl Into<String>) -> Self {
        self.copies.push(address.into());
        self
    }

    /// A recipient whom nobody else can see.
    pub fn hidden_copy_to(mut self, address: impl Into<String>) -> Self {
        self.hidden.push(address.into());
        self
    }

    /// Instead of `mail.from`.
    pub fn from(mut self, address: impl Into<String>) -> Self {
        self.from = Some(address.into());
        self
    }

    /// Answers go to this address.
    pub fn reply_to(mut self, address: impl Into<String>) -> Self {
        self.reply_to = Some(address.into());
        self
    }

    /// What the mail is about.
    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = subject.into();
        self
    }

    /// The mail as plain text.
    pub fn text(mut self, content: impl Display) -> Self {
        self.text = written(content);
        self.broken |= self.text.is_none();
        self
    }

    /// The mail as HTML. Give a text too, for those that do not show HTML.
    pub fn html(mut self, content: impl Display) -> Self {
        self.html = written(content);
        self.broken |= self.html.is_none();
        self
    }

    /// `kind` is a media type such as `application/pdf`.
    pub fn attach(
        mut self,
        name: impl Into<String>,
        kind: impl Into<String>,
        content: impl Into<Vec<u8>>,
    ) -> Self {
        self.files.push((name.into(), kind.into(), content.into()));
        self
    }

    pub(crate) fn write(self, sender: Option<&Mailbox>) -> Result<(Message, KeptMail), MailError> {
        if self.broken {
            return Err(MailError::Content("a template failed"));
        }
        let text = match (self.text, &self.html) {
            (Some(text), _) => text,
            (None, Some(html)) => plain_text(html),
            (None, None) => return Err(MailError::Content("it has no text")),
        };
        let from = match &self.from {
            Some(from) => address(from, "sender")?,
            None => sender.cloned().ok_or(MailError::NoSender)?,
        };
        let mut kept = KeptMail {
            at: now(),
            from: from.to_string(),
            to: Vec::new(),
            subject: self.subject.clone(),
            text: text.clone(),
            html: self.html.clone(),
            attachments: self.files.iter().map(|(name, ..)| name.clone()).collect(),
        };
        let mut message = Message::builder().from(from).subject(self.subject);
        for to in &self.to {
            message = message.to(address(to, "recipient")?);
        }
        for copy in &self.copies {
            message = message.cc(address(copy, "copy")?);
        }
        for hidden in &self.hidden {
            message = message.bcc(address(hidden, "hidden copy")?);
        }
        if let Some(reply_to) = &self.reply_to {
            message = message.reply_to(address(reply_to, "address for answers")?);
        }
        kept.to.extend([self.to, self.copies, self.hidden].concat());
        let content = match self.html {
            Some(html) => MultiPart::alternative_plain_html(text, html),
            None => MultiPart::mixed().singlepart(SinglePart::plain(text)),
        };
        let content = if self.files.is_empty() {
            content
        } else {
            let mut whole = MultiPart::mixed().multipart(content);
            for (name, kind, file) in self.files {
                let kind = ContentType::parse(&kind)
                    .map_err(|_| MailError::Content("the type of a file is not a media type"))?;
                whole = whole.singlepart(Attachment::new(name).body(file, kind));
            }
            whole
        };
        let message = message
            .multipart(content)
            .map_err(|_| MailError::Content("a header is not valid"))?;
        Ok((message, kept))
    }
}
