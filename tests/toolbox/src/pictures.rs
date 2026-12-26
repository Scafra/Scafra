//! Files in a storage.

use std::time::Duration;

use scafra::prelude::*;
use scafra_storage::{Storage, StoredFile};

#[put("/pictures/{*path}")]
#[public]
#[limits(body = "30MB")]
async fn receive(
    storage: Storage,
    Path(path): Path<String>,
    upload: Upload,
) -> Result<Json<StoredFile>> {
    Ok(Json(storage.receive(&path, upload).await?))
}

#[get("/pictures/{*path}")]
#[public]
async fn show(storage: Storage, Path(path): Path<String>) -> Result<Download> {
    Ok(storage.download(&path).await?)
}

#[get("/picture-links/{*path}")]
#[public]
async fn link(storage: Storage, Path(path): Path<String>) -> Result<String> {
    Ok(storage.link(&path, Duration::from_secs(60)).await?)
}

#[get("/picture-list")]
#[public]
async fn list(storage: Storage) -> Result<Json<Vec<StoredFile>>> {
    Ok(Json(storage.list("a").await?))
}

#[post("/picture-copies")]
#[public]
async fn copy(storage: Storage, Json((from, to)): Json<(String, String)>) -> Result<NoContent> {
    storage.copy(&from, &to).await?;
    storage.delete(&from).await?;
    // It is gone, which is what was asked for.
    storage.delete(&from).await?;
    let invoices = storage.disk("invoices")?;
    invoices.put("copied.txt", to).await?;
    assert!(!storage.exists("copied.txt").await?);
    assert_eq!(invoices.list("").await?.len(), 1);
    Ok(NoContent)
}

#[cfg(test)]
mod tests {
    use scafra::{test::TestApp, web::axum::body::Body};

    use super::*;

    /// A file of this size is sent to a cloud in several parts.
    const IN_PARTS: u32 = 12_000_001;

    /// What every kind of storage must do.
    async fn check(app: &TestApp, size: u32) {
        let put = |path: &str, body: Vec<u8>| app.put(&format!("/pictures/{path}")).body(body);
        let stored = put("a/one.png", vec![1; 1000]).await.assert_status(200);
        let stored: StoredFile = stored.json();
        assert_eq!((&*stored.path, stored.bytes), ("a/one.png", 1000));
        assert!(stored.changed > 0);
        let seen = app.get("/pictures/a/one.png").await.assert_status(200);
        assert_eq!(seen.header("content-type"), Some("image/png"));
        assert_eq!(seen.header("content-length"), Some("1000"));
        assert_eq!(seen.body.to_vec(), vec![1; 1000]);

        // It replaces, and large files arrive whole.
        let large: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        put("a/one.png", large.clone()).await.assert_status(200);
        let seen = app.get("/pictures/a/one.png").await;
        assert!(seen.body.as_ref() == large.as_slice());
        put("a/b/empty.txt", vec![]).await.assert_status(200);
        put("other/two.png", vec![2; 10]).await.assert_status(200);
        let list: Vec<StoredFile> = app.get("/picture-list").await.json();
        let paths: Vec<_> = list.iter().map(|file| (&*file.path, file.bytes)).collect();
        assert_eq!(
            paths,
            [("a/b/empty.txt", 0), ("a/one.png", u64::from(size))]
        );

        // A page that somebody sent does not run in the application.
        put("a/page.html", b"<script>".to_vec())
            .await
            .assert_status(200);
        let page = app.get("/pictures/a/page.html").await;
        assert_eq!(
            page.header("content-type"),
            Some("application/octet-stream")
        );
        assert!(page.header("content-disposition").is_some());

        // An upload that stops leaves nothing.
        let pieces = futures_util::stream::iter([
            Ok(vec![3; size as usize / 2]),
            Err(std::io::Error::other("the client went away")),
        ]);
        let stopped = app
            .put("/pictures/a/half.png")
            .body(Body::from_stream(pieces));
        assert!(stopped.await.status.is_client_error());
        app.get("/pictures/a/half.png").await.assert_status(404);

        for wrong in ["%2e%2e/secret", "a/../../secret", "a//b", "a%5Cb", "a/%00"] {
            let refused = put(wrong, vec![1]).await;
            assert_eq!(refused.status, 404, "{wrong}");
        }

        let moved = ("a/one.png", "c/moved.png");
        app.post("/picture-copies")
            .json(&moved)
            .await
            .assert_status(204);
        app.get("/pictures/a/one.png").await.assert_status(404);
        app.get("/pictures/c/moved.png").await.assert_status(200);
    }

    async fn check_links_of_the_application(app: &TestApp) {
        let put = app.put("/pictures/a/b%C3%A6r%201.png").body(vec![1; 10]);
        put.await.assert_status(200);
        let link = app
            .get("/picture-links/a/b%C3%A6r%201.png")
            .await
            .assert_status(200);
        let link = link.text();
        app.get(&link).await.assert_status(200);
        for (from, to) in [
            ("a/", "c/"),
            ("default", "invoices"),
            ("expires=1", "expires=2"),
            ("signature=", "signature=A"),
        ] {
            assert!(link.contains(from), "{link}");
            app.get(&link.replacen(from, to, 1))
                .await
                .assert_status(404);
        }
        app.advance(Duration::from_secs(61)).await;
        app.get(&link).await.assert_status(404);
    }

    #[scafra::test]
    async fn files_in_memory(app: TestApp) {
        check(&app, IN_PARTS).await;
        check_links_of_the_application(&app).await;
    }

    #[scafra::test(config("storage.url" = "file:target/storage"))]
    async fn files_on_disk(app: TestApp) {
        check(&app, IN_PARTS).await;
        check_links_of_the_application(&app).await;
    }

    /// Start one with:
    /// `docker run -p 59000:9000 -e RUSTFS_ACCESS_KEY=scafra-test -e RUSTFS_SECRET_KEY=only-for-tests rustfs/rustfs /data`
    /// and make the bucket `scafra-test`.
    #[scafra::test(config(
        "storage.url" = "s3://scafra-test/uploads",
        "storage.endpoint" = "http://127.0.0.1:59000",
        "storage.region" = "us-east-1",
        "storage.access_key" = "scafra-test",
        "storage.secret_key" = "only-for-tests"
    ))]
    #[ignore = "needs a server with the API of S3"]
    async fn files_in_a_bucket(app: TestApp) {
        check(&app, IN_PARTS).await;
        let link = app.get("/picture-links/c/moved.png").await.text();
        assert!(link.starts_with("http://127.0.0.1:59000/scafra-test/uploads/test_"));
        assert!(link.contains("X-Amz-Signature="), "{link}");
    }

    /// The account and the key are those that everybody has for Azurite. Start it
    /// with `docker run -p 59010:10000 mcr.microsoft.com/azure-storage/azurite
    /// azurite-blob --blobHost 0.0.0.0` and make the container `scafra-test`.
    #[scafra::test(config(
        "storage.url" = "az://scafra-test/uploads",
        "storage.endpoint" = "http://127.0.0.1:59010/devstoreaccount1",
        "storage.access_key" = "devstoreaccount1",
        "storage.secret_key" = "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw=="
    ))]
    #[ignore = "needs Azurite"]
    async fn files_at_azure(app: TestApp) {
        check(&app, IN_PARTS).await;
        let link = app.get("/picture-links/c/moved.png").await.text();
        assert!(link.contains("sig="), "{link}");
        assert_eq!(status(&link), "200");
        assert_eq!(status(&link.replacen("sig=", "sig=A", 1)), "403");
    }

    /// What somebody outside the application gets at this address.
    fn status(link: &str) -> String {
        let seen = std::process::Command::new("curl")
            .args([
                "--noproxy",
                "*",
                "-so",
                "/dev/null",
                "-w",
                "%{http_code}",
                link,
            ])
            .output()
            .unwrap();
        String::from_utf8(seen.stdout).unwrap()
    }

    /// Start it with `docker run -p 59011:4443 tustvold/fake-gcs-server -scheme http
    /// -public-host 127.0.0.1:59011` and make the bucket `scafra-test`.
    #[scafra::test(config(
        "storage.url" = "gs://scafra-test/uploads",
        "storage.endpoint" = "http://127.0.0.1:59011",
        "storage.secret_key" = r#"{"private_key":"none","private_key_id":"none","client_email":"none","disable_oauth":true}"#
    ))]
    #[ignore = "needs fake-gcs-server"]
    async fn files_at_google(app: TestApp) {
        // This one cannot receive a file in parts, as the real one can.
        check(&app, 2_000_000).await;
    }
}
