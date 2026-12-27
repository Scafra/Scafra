//! The address that clients connect to.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use futures_util::{stream::SelectAll, Stream, StreamExt};
use scafra::{
    prelude::*,
    web::{
        axum::{extract::RawQuery, http::HeaderMap},
        Event, SocketError,
    },
    AuthenticationChallenge,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::{
    hub::{Following, Letter},
    names, Channel, ChannelRule, ChannelSettings, Channels,
};

/// The name of a user's own channel.
const ME: &str = "me";

/// `GET /channels`, as a web socket or as server-sent events.
#[controller("/channels", public)]
#[derive(Clone)]
pub struct ChannelRoutes {
    channels: Channels,
    rules: Vec<Arc<dyn ChannelRule>>,
    settings: Settings<ChannelSettings>,
}

/// What a client gets.
#[derive(Debug, Serialize)]
struct Message<'a> {
    /// The name that the client used.
    channel: &'a str,
    event: &'a str,
    data: &'a RawValue,
}

/// What a web socket may say.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Wish {
    Follow(String),
    Leave(String),
}

type Letters = std::pin::Pin<Box<dyn Stream<Item = String> + Send>>;

#[routes]
impl ChannelRoutes {
    /// Follows channels: `?follow=orders/7&follow=me`.
    #[get("/")]
    async fn connect(
        &self,
        RawQuery(query): RawQuery,
        headers: HeaderMap,
        user: Option<CurrentUser>,
        live: LiveEvents,
        socket: Result<Socket, Response>,
    ) -> Result<Response> {
        let asked = asked(query.as_deref().unwrap_or_default())?;
        if asked.len() > self.settings.max_followed {
            return Err(AppError::public_validation("too many channels"));
        }
        let mut letters = SelectAll::new();
        for name in asked {
            letters.push(self.follow(user.as_ref(), &name).await?);
        }
        let age = Duration::from_secs(self.settings.max_age_seconds);
        if headers.contains_key("upgrade") {
            return Ok(match socket {
                Ok(socket) => {
                    let this = self.clone();
                    socket.open(move |connection| async move {
                        let talk = this.talk(connection, user, letters);
                        // Dropping the connection closes it.
                        tokio::time::timeout(age, talk).await.unwrap_or(Ok(()))
                    })
                }
                Err(refused) => refused,
            });
        }
        if letters.is_empty() {
            return Err(AppError::public_validation("say what to `follow`"));
        }
        Ok(live.run(move |sender| async move {
            let send = async {
                // The client knows with it that it misses nothing from now on.
                sender
                    .send(Event::default().event("open").data("{}"))
                    .await?;
                while let Some(letter) = letters.next().await {
                    sender.send(Event::default().data(letter)).await?;
                }
                Ok(())
            };
            tokio::time::timeout(age, send).await.unwrap_or(Ok(()))
        }))
    }
}

impl ChannelRoutes {
    async fn talk(
        &self,
        mut connection: scafra::web::Connection,
        user: Option<CurrentUser>,
        first: SelectAll<Letters>,
    ) -> Result<(), SocketError> {
        let mut followed: BTreeMap<String, SelectAll<Letters>> = BTreeMap::new();
        // Those of the address belong together, and cannot be left.
        followed.insert(String::new(), first);
        loop {
            let next = async {
                let all = followed.values_mut().filter(|letters| !letters.is_empty());
                let mut all = all
                    .map(StreamExt::next)
                    .collect::<futures_util::stream::FuturesUnordered<_>>();
                match all.next().await {
                    Some(Some(letter)) => letter,
                    _ => std::future::pending().await,
                }
            };
            tokio::select! {
                letter = next => connection.send_text(letter).await?,
                wish = connection.receive_json::<Wish>() => match wish {
                    None => return Ok(()),
                    Some(Err(_)) => {
                        let answer = serde_json::json!({ "error": "say `follow` or `leave`" });
                        connection.send_json(&answer).await?;
                    }
                    Some(Ok(Wish::Leave(name))) => {
                        followed.remove(&name);
                        connection.send_json(&serde_json::json!({ "left": name })).await?;
                    }
                    Some(Ok(Wish::Follow(name))) => {
                        let full = followed.len() > self.settings.max_followed;
                        let answer = if full {
                            Err(AppError::Forbidden)
                        } else {
                            self.follow(user.as_ref(), &name).await
                        };
                        let answer = match answer {
                            Ok(letters) => {
                                followed.insert(name.clone(), SelectAll::from_iter([letters]));
                                serde_json::json!({ "following": name })
                            }
                            Err(_) => serde_json::json!({ "refused": name }),
                        };
                        connection.send_json(&answer).await?;
                    }
                },
            }
        }
    }

    /// The messages of a channel, if this user may see them. Every refusal is
    /// the same, so it does not tell what exists.
    async fn follow(&self, user: Option<&CurrentUser>, name: &str) -> Result<Letters> {
        let channel = if name == ME {
            let user = user.ok_or_else(sign_in)?;
            names::of_user(user).ok_or(AppError::Forbidden)?
        } else {
            self.check(user, name).await?;
            name.to_owned()
        };
        let following = self.channels.follow(channel);
        Ok(read(following, name.to_owned()))
    }

    async fn check(&self, user: Option<&CurrentUser>, name: &str) -> Result<()> {
        let refused = || match user {
            Some(_) => AppError::Forbidden,
            None => sign_in(),
        };
        if !names::is_valid(name) {
            return Err(refused());
        }
        let found = self.rules.iter().find_map(|rule| {
            Channel::matching(rule.pattern(), name).map(|channel| (rule, channel))
        });
        let (rule, channel) = found.ok_or_else(refused)?;
        let question = rule.allows(user, &channel);
        // The rule sees the user in services too, also in an open web socket.
        let answer = match user {
            Some(user) => user.clone().run(question).await,
            None => question.await,
        };
        match answer {
            Ok(true) => Ok(()),
            Ok(false) => Err(refused()),
            Err(error) => {
                tracing::debug!(%error, pattern = rule.pattern(), "a channel was refused");
                Err(refused())
            }
        }
    }
}

fn read(following: Following, name: String) -> Letters {
    Box::pin(futures_util::stream::unfold(
        (following, name),
        |(mut following, name)| async move {
            let letter = following.next().await;
            let text = write(&name, letter.as_deref());
            Some((text, (following, name)))
        },
    ))
}

fn write(channel: &str, letter: Option<&Letter>) -> String {
    let (event, data) = match letter {
        Some(letter) => (&*letter.event, serde_json::from_str(&letter.data).ok()),
        None => ("missed", None),
    };
    let message = Message {
        channel,
        event,
        data: data.unwrap_or(RawValue::NULL),
    };
    // Text and checked JSON can always be written.
    serde_json::to_string(&message).unwrap_or_default()
}

fn sign_in() -> AppError {
    AppError::Unauthorized(AuthenticationChallenge::bearer())
}

fn asked(query: &str) -> Result<Vec<String>> {
    let mut asked = Vec::new();
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        match &*key {
            "follow" if asked.iter().any(|name| *name == value) => {}
            "follow" => asked.push(value.into_owned()),
            _ => return Err(AppError::public_validation("only `follow` is known here")),
        }
    }
    Ok(asked)
}
