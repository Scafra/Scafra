//! What only happens with real connections.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    http::HeaderMap,
    response::Redirect,
    routing::{get, post},
    Router,
};
use scafra_client::{
    Answer, Client, ClientError, ClientSettings, Clients, ClientsSettings, Method, OAuthSettings,
    OutboundSettings, PublicWeb, StatusCode,
};

async fn serve(router: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

fn client(url: String, change: impl FnOnce(&mut ClientSettings)) -> Result<Client, ClientError> {
    let mut settings = ClientSettings {
        url: Some(url),
        retry_delay_ms: 1,
        ..ClientSettings::default()
    };
    change(&mut settings);
    let all = [("other".to_owned(), settings)].into_iter().collect();
    Clients::new(ClientsSettings { all }).client("other", None)
}

async fn get_path(client: &Client, path: &'static str) -> Result<Answer, ClientError> {
    client.call(Method::GET, path).send().await
}

async fn text(client: &Client, path: &'static str) -> String {
    get_path(client, path).await.unwrap().text().unwrap()
}

#[tokio::test]
async fn a_client_always_has_a_limit_and_reads_no_more_than_it_may() {
    let error = client("http://127.0.0.1:1".to_owned(), |settings| {
        settings.timeout_ms = 0;
    })
    .unwrap_err();
    assert!(error.to_string().contains("timeout_ms"), "{error}");

    let slow = get(|| async { tokio::time::sleep(Duration::from_secs(60)).await });
    let router = Router::new()
        .route("/slow", slow)
        .route("/large", get(|| async { "x".repeat(2_000) }));
    let address = serve(router).await;
    let client = client(format!("http://{address}"), |settings| {
        settings.timeout_ms = 200;
        settings.retries = 0;
        settings.max_answer_bytes = 1_000;
    })
    .unwrap();
    let error = get_path(&client, "/slow").await.unwrap_err();
    assert!(matches!(error, ClientError::Timeout("other")), "{error:?}");
    let error = get_path(&client, "/large").await.unwrap_err();
    assert!(matches!(error, ClientError::Answer { .. }), "{error:?}");
}

#[tokio::test]
async fn a_redirect_leads_only_where_the_client_may_go() {
    let token = |headers: HeaderMap| async move { format!("{:?}", headers.get("authorization")) };
    let elsewhere = serve(Router::new().route("/", get(token))).await;
    // The same computer under another name.
    let to = format!("http://localhost:{}/", elsewhere.port());
    let router = Router::new()
        .route(
            "/away",
            get(move || async move { Redirect::temporary(&to) }),
        )
        .route("/here", get(|| async { Redirect::temporary("/end") }))
        .route("/round", get(|| async { Redirect::temporary("/round") }))
        .route("/end", get(|| async { "the end" }));
    let url = format!("http://{}", serve(router).await);

    let strict = client(url.clone(), |settings| settings.retries = 0).unwrap();
    assert_eq!(text(&strict, "/here").await, "the end");
    for path in ["/away", "/round"] {
        let error = get_path(&strict, path).await.unwrap_err();
        assert!(
            matches!(error, ClientError::Address("other")),
            "{path}: {error:?}"
        );
    }
    let open = client(url, |settings| {
        settings.allowed_hosts = vec!["localhost".to_owned()];
        settings.bearer = Some("secret".to_owned().into());
    })
    .unwrap();
    // The other host does not get the token of the first.
    assert_eq!(text(&open, "/away").await, "None");
}

#[tokio::test]
async fn a_name_that_points_into_the_network_is_not_called() {
    let address = serve(Router::new().route("/", get(|| async { "inside" }))).await;
    let web = PublicWeb::new(&OutboundSettings::default()).unwrap();
    for inside in [
        format!("http://localhost:{}/", address.port()),
        format!("http://{address}/"),
    ] {
        let error = web.get(&inside).unwrap().send().await.unwrap_err();
        assert!(
            matches!(error, ClientError::Address(_)),
            "{inside}: {error:?}"
        );
    }
}

#[tokio::test]
async fn a_token_from_an_oauth_server_is_used_until_it_is_refused() {
    let issued = Arc::new(AtomicU32::new(0));
    let (issues, checks) = (Arc::clone(&issued), Arc::clone(&issued));
    let token = move |headers: HeaderMap, body: String| {
        let number = 1 + issues.fetch_add(1, Ordering::SeqCst);
        async move {
            assert_eq!(body, "grant_type=client_credentials&scope=payments");
            assert_eq!(headers["authorization"], "Basic c2hvcDpzZWNyZXQ=");
            format!("{{\"access_token\": \"t{number}\", \"expires_in\": 600}}")
        }
    };
    let accepted = Arc::new(AtomicU32::new(1));
    let accepts = Arc::clone(&accepted);
    let guarded = move |headers: HeaderMap| {
        let wanted = format!("Bearer t{}", accepts.load(Ordering::SeqCst));
        async move {
            match headers.get("authorization") {
                Some(value) if value == wanted.as_str() => StatusCode::NO_CONTENT,
                _ => StatusCode::UNAUTHORIZED,
            }
        }
    };
    let router = Router::new()
        .route("/token", post(token))
        .route("/guarded", get(guarded));
    let address = serve(router).await;
    let client = client(format!("http://{address}"), |settings| {
        settings.oauth = Some(OAuthSettings {
            token_url: format!("http://{address}/token"),
            client_id: "shop".to_owned(),
            client_secret: "secret".to_owned().into(),
            scope: Some("payments".to_owned()),
        });
    })
    .unwrap();
    let (first, second) =
        tokio::join!(get_path(&client, "/guarded"), get_path(&client, "/guarded"));
    first.unwrap();
    second.unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 1);

    accepted.store(2, Ordering::SeqCst);
    let error = get_path(&client, "/guarded").await.unwrap_err();
    assert_eq!(error.status(), Some(401));
    get_path(&client, "/guarded").await.unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 2);
}
