//! Notifications, and channels with their rules.

use scafra::prelude::*;
use scafra_channels::{async_trait, Channel, ChannelRule, Channels};
use scafra_mail::Mail;
use scafra_notifications::{Notification, Notifications, Recipient, StoredNotification, Ways};
use serde::Serialize;

/// Parcels belong to the user whose name they begin with.
#[service]
pub struct ParcelChannel;

#[async_trait]
impl ChannelRule for ParcelChannel {
    fn pattern(&self) -> &str {
        "parcels/{owner}/{number}"
    }

    async fn allows(&self, user: Option<&CurrentUser>, channel: &Channel) -> Result<bool> {
        let _number: u32 = channel.parse("number")?;
        // The same user, as a service would see it.
        assert_eq!(user.cloned(), CurrentUser::current());
        Ok(user.and_then(CurrentUser::name) == channel.get("owner"))
    }
}

/// For everybody.
#[service]
pub struct WeatherChannel;

#[async_trait]
impl ChannelRule for WeatherChannel {
    fn pattern(&self) -> &str {
        "weather"
    }

    async fn allows(&self, _: Option<&CurrentUser>, _: &Channel) -> Result<bool> {
        Ok(true)
    }
}

#[post("/news/{*channel}")]
#[public]
async fn publish(channels: Channels, Path(channel): Path<String>, text: String) -> Result<()> {
    Ok(channels.send(&channel, "news", &text).await?)
}

#[derive(Serialize)]
pub struct ParcelSent {
    number: u32,
}

impl Notification for ParcelSent {
    const NAME: &'static str = "parcel_sent";

    fn ways(&self, ways: Ways) -> Ways {
        ways.inbox().live().webhook().mail(|address| {
            Mail::to(address)
                .subject(format!("Parcel {}", self.number))
                .text("It is on its way.")
        })
    }
}

/// Fails after sending when `number` is 0.
#[post("/parcels/{user}/{number}")]
#[public]
#[transactional]
async fn send_parcel(
    notifications: Notifications,
    Path((user, number)): Path<(String, u32)>,
) -> Result<()> {
    let to = Recipient::user(&CurrentUser::new(&*user))
        .mail(format!("{user}@example.com"))
        .webhook(
            "https://hooks.example.com/parcels",
            "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw",
        );
    notifications.send(&to, &ParcelSent { number }).await?;
    if number == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

#[get("/inbox")]
#[authenticated]
async fn inbox(
    notifications: Notifications,
    user: CurrentUser,
) -> Result<Json<(i64, Vec<StoredNotification>)>> {
    let unread = notifications.unread(&user).await?;
    Ok(Json((unread, notifications.inbox(&user, 20).await?)))
}

#[post("/inbox/{id}/read")]
#[authenticated]
async fn read(
    notifications: Notifications,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<()> {
    Ok(notifications.mark_read(&user, &id).await?)
}

#[cfg(test)]
mod tests {
    use futures_util::StreamExt;
    use scafra::test::TestApp;
    use scafra_client::{FakeHttp, Reply};
    use serde_json::{json, Value};

    #[scafra::test(server)]
    async fn nobody_can_follow_the_channel_of_another_user(app: TestApp) {
        let ada = app.as_user("ada");
        for refused in [
            "parcels/bob/1",
            "parcels/ada/x",
            "parcels/ada",
            "unknown",
            "//0//bob",
        ] {
            let path = format!("/channels?follow={refused}");
            ada.get(&path).await.assert_status(403);
            assert_eq!(ada.socket(&path).await.unwrap_err().status, 403);
        }
        app.get("/channels?follow=me").await.assert_status(401);
        app.get("/channels?follow=parcels/ada/1")
            .await
            .assert_status(401);
        app.get("/channels").await.assert_status(400);

        let mut bob = app
            .as_user("bob")
            .socket("/channels?follow=me")
            .await
            .unwrap();
        let mut socket = ada.socket("/channels?follow=me").await.unwrap();
        for name in ["parcels/bob/1", "parcels/ada/1", "weather"] {
            socket.send_json(&json!({ "follow": name })).await;
        }
        let next = |answer: Option<Value>| answer.unwrap();
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "refused": "parcels/bob/1" })
        );
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "following": "parcels/ada/1" })
        );
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "following": "weather" })
        );

        for channel in ["parcels/bob/1", "parcels/ada/1"] {
            let path = format!("/news/{channel}");
            app.post(&path)
                .header("content-type", "text/plain")
                .body(channel)
                .await
                .assert_status(200);
        }
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "channel": "parcels/ada/1", "event": "news", "data": "parcels/ada/1" })
        );
        socket.send_json(&json!({ "leave": "parcels/ada/1" })).await;
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "left": "parcels/ada/1" })
        );
        app.post("/news/parcels/ada/1")
            .body("gone")
            .await
            .assert_status(200);
        app.post("/parcels/ada/7").await.assert_status(200);
        app.post("/parcels/bob/8").await.assert_status(200);
        assert_eq!(
            next(socket.receive_json().await),
            json!({ "channel": "me", "event": "parcel_sent", "data": { "number": 7 } })
        );
        assert_eq!(next(bob.receive_json().await)["data"]["number"], 8);
    }

    #[scafra::test]
    async fn events_from_the_server_carry_channels_too(app: TestApp) {
        let request = scafra::web::axum::http::Request::get("/channels?follow=weather");
        let request = request
            .body(scafra::web::axum::body::Body::empty())
            .unwrap();
        let answer = tower::ServiceExt::oneshot(app.service(), request)
            .await
            .unwrap();
        assert_eq!(answer.headers()["content-type"], "text/event-stream");
        let mut body = answer.into_body().into_data_stream();
        let mut next = async || String::from_utf8(body.next().await.unwrap().unwrap().to_vec());
        assert_eq!(next().await.unwrap(), "event: open\ndata: {}\n\n");
        app.post("/news/weather")
            .body("rain")
            .await
            .assert_status(200);
        assert_eq!(
            next().await.unwrap(),
            "data: {\"channel\":\"weather\",\"event\":\"news\",\"data\":\"rain\"}\n\n"
        );
        // Slow clients are told. The buffer has 64 messages.
        for _ in 0..100 {
            app.post("/news/weather")
                .body("rain")
                .await
                .assert_status(200);
        }
        let mut missed = false;
        for _ in 0..40 {
            missed |= next().await.unwrap().contains("\"event\":\"missed\"");
        }
        assert!(missed);
    }

    #[scafra::test]
    async fn one_message_goes_every_way(app: TestApp) {
        let network = app.shared::<FakeHttp>();
        network.answer(
            "public_web",
            "POST https://hooks.example.com/parcels",
            Reply::status(503),
        );
        app.post("/parcels/ada/0").await.assert_status(404);
        app.post("/parcels/ada/7").await.assert_status(200);
        app.settle().await;

        let mails = app.shared::<scafra_mail::Outbox>().all();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].subject, "Parcel 7");

        let ada = app.as_user("ada");
        let (unread, stored) = ada.get("/inbox").await.json::<(i64, Vec<Value>)>();
        assert_eq!((unread, stored.len()), (1, 1));
        assert_eq!(stored[0]["data"], json!({ "number": 7 }));
        let path = format!("/inbox/{}/read", stored[0]["id"].as_str().unwrap());
        app.as_user("bob").post(&path).await.assert_status(404);
        ada.post(&path).await.assert_status(200);
        ada.post(&path).await.assert_status(200);
        assert_eq!(ada.get("/inbox").await.json::<(i64, Vec<Value>)>().0, 0);

        // The webhook was down. It is tried again, and the mail is not.
        app.advance(std::time::Duration::from_secs(3600)).await;
        app.settle().await;
        let calls = network.sent("public_web");
        assert!(calls.len() > 1, "{calls:?}");
        for call in &calls {
            assert_eq!(call.json::<Value>()["type"], "parcel_sent");
            assert_eq!(call.header("webhook-id"), calls[0].header("webhook-id"));
        }
        assert_ne!(
            calls[0].header("webhook-signature"),
            calls[1].header("webhook-signature")
        );
        assert_eq!(app.shared::<scafra_mail::Outbox>().all().len(), 1);
    }
}
