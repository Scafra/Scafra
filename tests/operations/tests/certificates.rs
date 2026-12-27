//! Two services know each other by their certificates.
#![cfg(unix)]

mod process;

use std::{fs, path::Path, time::Duration};

use process::{free_port, Application};
use rcgen::{CertificateParams, CertifiedIssuer, IsCa, KeyPair, SanType};
use reqwest::{Certificate, Client, Identity};

type Authority = CertifiedIssuer<'static, KeyPair>;

/// A certificate and its key, for this computer and with an address.
fn certificate(authority: &Authority, address: &str) -> (String, String) {
    let mut wanted = CertificateParams::new(["127.0.0.1".to_owned()]).unwrap();
    let address = SanType::URI(address.try_into().unwrap());
    wanted.subject_alt_names.push(address);
    let key = KeyPair::generate().unwrap();
    let made = wanted.signed_by(&key, authority).unwrap();
    (made.pem(), key.serialize_pem())
}

fn replace(folder: &Path, name: &str, text: &str) {
    fs::write(folder.join("next"), text).unwrap();
    fs::rename(folder.join("next"), folder.join(name)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_is_known_by_its_certificate_and_renews_it() {
    let folder = std::env::temp_dir().join(format!("scafra-services-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let mut wanted = CertificateParams::default();
    wanted.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let authority = Authority::self_signed(wanted, KeyPair::generate().unwrap()).unwrap();
    let server = certificate(&authority, "spiffe://shop/books");
    replace(&folder, "ca.crt", &authority.pem());
    replace(&folder, "server.crt", &server.0);
    replace(&folder, "server.key", &server.1);
    let stranger = certificate(&authority, "spiffe://shop/stranger");
    let stranger = format!("{}{}", stranger.0, stranger.1);
    replace(&folder, "identity.pem", &stranger);

    let port = free_port().to_string();
    let text = format!(
        "{base}security:
  enabled: true
  certificates:
    - {{ name: \"spiffe://shop/orders\", roles: [bookkeeper] }}
",
        base = include_str!("../application.yaml").replace(
            "server:\n",
            &format!(
                "server:\n  tls: {{ http3: true, http3_public_port: 443, client_ca: {0}/ca.crt, client_certificates: optional }}\n",
                folder.display()
            )
        ),
    );
    replace(&folder, "application.yaml", &text);
    let application = Application::start_at(
        &[
            ("SCAFRA_CONFIG_DIR", folder.to_str().unwrap()),
            (
                "SCAFRA_SERVER_TLS_CERTIFICATE",
                folder.join("server.crt").to_str().unwrap(),
            ),
            (
                "SCAFRA_SERVER_TLS_KEY",
                folder.join("server.key").to_str().unwrap(),
            ),
            (
                "SCAFRA_CLIENTS__NOTEBOOK__CA_FILE",
                folder.join("ca.crt").to_str().unwrap(),
            ),
            (
                "SCAFRA_CLIENTS__NOTEBOOK__IDENTITY_FILE",
                folder.join("identity.pem").to_str().unwrap(),
            ),
            ("SCAFRA_ACTUATOR_PORT", &port),
        ],
        Some(&port),
    )
    .await;
    let url = |path: &str| application.url(path).replace("http://", "https://");
    let trusted = || {
        let authority = Certificate::from_pem(authority.pem().as_bytes()).unwrap();
        Client::builder()
            .use_rustls_tls()
            .add_root_certificate(authority)
    };
    let get = |client: Client, path: &'static str| {
        let url = url(path);
        async move {
            let answer = client.get(url).send().await.unwrap();
            (answer.status().as_u16(), answer.text().await.unwrap())
        }
    };

    let nobody = trusted().build().unwrap();
    let answer = nobody.get(url("/names")).send().await.unwrap();
    assert_eq!(answer.headers()["alt-svc"], "h3=\":443\"; ma=86400");
    assert_eq!(get(nobody.clone(), "/names").await, (200, String::new()));
    assert_eq!(get(nobody, "/books").await.0, 403);
    let identity = Identity::from_pem(stranger.as_bytes()).unwrap();
    let known = trusted().identity(identity).build().unwrap();
    let (_, names) = get(known.clone(), "/names").await;
    assert_eq!(names, "spiffe://shop/stranger");
    assert_eq!(get(known, "/books").await.0, 403);

    // The files of the calling service are renewed while it runs.
    let orders = certificate(&authority, "spiffe://shop/orders");
    replace(
        &folder,
        "identity.pem",
        &format!("{}{}", orders.0, orders.1),
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let answer = get(trusted().build().unwrap(), "/far-books").await;
    assert_eq!(answer, (200, "spiffe://shop/orders".to_owned()));
    application.stop().await;
    fs::remove_dir_all(folder).unwrap();
}
