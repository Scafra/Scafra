//! The database finds what means the same.
//!
//! ```text
//! SCAFRA_DEV_POSTGRES_IMAGE=pgvector/pgvector:pg17 cargo test
//! cargo test --no-default-features --features mysql
//! ```

#[cfg(feature = "postgres")]
mod products;

#[scafra::main]
async fn main() {}

#[cfg(test)]
mod tests {
    use scafra::{data::Tenant, prelude::*};
    use scafra_ai::Documents;

    async fn check(documents: Documents) {
        let put = |id: &'static str, text: &'static str| documents.put("handbook", id, text);
        put("holidays", "Everybody has six weeks of holidays.")
            .await
            .expect("kept");
        put("bread", "Bread is baked at four in the morning.")
            .await
            .expect("kept");
        put("cars", "Cars are washed on Fridays.")
            .await
            .expect("kept");
        assert!(!put("cars", "Cars are washed on Fridays.")
            .await
            .expect("the same"));
        let theirs = Tenant::new("acme").expect("a name");
        let put = documents.put("handbook", "holidays", "Acme has two weeks of holidays.");
        theirs.clone().scope(put).await.expect("kept");

        let question = "How many weeks of holidays?";
        let found = documents
            .search("handbook", question, 2)
            .await
            .expect("found");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text, "Everybody has six weeks of holidays.");
        assert!(
            found[0].score > 0.4 && found[0].score > found[1].score,
            "{found:?}"
        );
        let found = theirs
            .scope(documents.search("handbook", question, 5))
            .await
            .expect("found");
        assert_eq!(found.len(), 1);
        assert!(found[0].text.starts_with("Acme"));
        assert!(documents
            .remove("handbook", "holidays")
            .await
            .expect("removed"));
    }

    #[scafra::test]
    async fn the_application_compares_in_any_database(documents: Documents) {
        check(documents).await;
    }

    #[cfg(feature = "postgres")]
    #[scafra::test(config("ai.documents.pgvector" = true))]
    async fn postgres_compares_with_an_index(documents: Documents, database: Db) {
        let index = "select 1 as found from pg_indexes where indexname = 'scafra_documents_place'";
        let index = database.statement(index).fetch_optional().await;
        assert!(index.expect("an answer").is_some());
        check(documents).await;
    }

    /// Prints what `docs/guide.md` says about speed.
    #[cfg(feature = "postgres")]
    #[scafra::test(config("ai.embeddings.dimensions" = 1536))]
    #[ignore = "takes a minute; run it with --release -- --ignored --nocapture"]
    async fn how_long_a_search_takes(documents: Documents, database: Db) {
        measure("compared by the application", &documents, &database, "decode(string_agg(lpad(to_hex((random() * 255)::int), 2, '0') || '00803f', ''), 'hex')").await;
    }

    #[cfg(feature = "postgres")]
    #[scafra::test(config("ai.embeddings.dimensions" = 1536, "ai.documents.pgvector" = true))]
    #[ignore = "takes minutes; run it with --release -- --ignored --nocapture"]
    async fn how_long_a_search_takes_with_an_index(documents: Documents, database: Db) {
        measure(
            "found by pgvector",
            &documents,
            &database,
            "array_agg(random() + 0.1)::vector",
        )
        .await;
    }

    #[cfg(feature = "postgres")]
    async fn measure(how: &str, documents: &Documents, database: &Db, place: &str) {
        let mut rows = 0;
        for more in [1_000, 9_000, 40_000] {
            let sql = format!(
                "insert into scafra_documents select '', 'all', 'd' || (n + {rows}), 0, 'text', \
                 (select {place} from generate_series(1, 1536) where n > 0), 'test', '', 0 \
                 from generate_series(1, {more}) n"
            );
            database.statement(sql).execute().await.expect("rows");
            // PostgreSQL does this by itself within a minute, and needs it to choose the index.
            let analyze = database
                .statement("analyze scafra_documents")
                .execute()
                .await;
            analyze.expect("statistics");
            rows += more;
            documents.search("all", "warm", 5).await.expect("found");
            let begun = std::time::Instant::now();
            for _ in 0..10 {
                assert_eq!(
                    documents
                        .search("all", "a question", 5)
                        .await
                        .expect("found")
                        .len(),
                    5
                );
            }
            println!(
                "{how}: {rows} parts, {:.1} ms",
                begun.elapsed().as_secs_f64() * 100.0
            );
        }
    }
}
