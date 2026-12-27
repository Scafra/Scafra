//! Batches: a file with prices, which can have a million rows.

use scafra::{jobs::JobQueue, prelude::*};
use scafra_batch::{Batches, Csv};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct Price {
    item: String,
    cents: i64,
}

#[derive(Serialize, Deserialize)]
pub struct ImportPrices {
    pub file: String,
    pub skip: u64,
}

async fn save(database: &Db, rows: &[Price]) -> Result<(), DataError> {
    let values = vec!["(?, ?)"; rows.len()].join(", ");
    let sql = format!("insert into prices (item, cents) values {values}");
    let rows = rows.iter().fold(database.statement(sql), |statement, row| {
        statement.bind(row.item.as_str()).bind(row.cents)
    });
    rows.execute().await.map(|_| ())
}

// [batch]
#[job(retries = 100)]
async fn import_prices(
    import: &ImportPrices,
    batches: Batches,
    database: Db,
) -> Result<(), scafra_batch::BatchError> {
    let done = batches
        .batch("import prices", &import.file)
        .chunk(500)
        .skip(import.skip)
        .run(Csv::<Price>::file(&import.file), |rows| {
            let database = database.clone();
            async move { save(&database, &rows).await }
        })
        .await?;
    println!(
        "runs={} items={} skipped={}",
        done.runs, done.items, done.skipped
    );
    Ok(())
}
// [/batch]

/// For the test that kills this process.
#[post("/imports")]
#[public]
async fn import(queue: JobQueue, Json(import): Json<ImportPrices>) -> Result<StatusCode> {
    queue.add(&import).await?;
    Ok(StatusCode::ACCEPTED)
}

#[get("/prices/sum")]
#[public]
async fn sum(database: Db) -> Result<String> {
    let sql =
        "select count(*) as n, count(distinct item) as items, sum(cents) as cents from prices";
    let row = database.statement(sql).fetch_optional().await?;
    let row = row.ok_or(AppError::NotFound)?;
    let (rows, items) = (row.integer("n")?, row.integer("items")?);
    Ok(format!(
        "{rows} rows, {items} items, {}",
        row.integer("cents")?
    ))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        },
        time::Duration,
    };

    use scafra::jobs::QueueState;
    use scafra_batch::{BatchError, BatchState, Items, Lines, Pages};

    use super::*;

    fn file(name: &str, content: &str) -> String {
        let place = std::env::temp_dir().join(format!("scafra-{}-{name}", std::process::id()));
        std::fs::write(&place, content).expect("a file");
        place.display().to_string()
    }

    #[scafra::test]
    async fn rows_that_fail_are_written_down(
        app: TestApp,
        queue: JobQueue,
        batches: Batches,
        database: Db,
    ) {
        let mut content = "item,cents\n".to_owned();
        for number in 2..=1200 {
            content += &match number {
                7 => "torn,many\n".to_owned(),
                700 => "torn,-1\n".to_owned(),
                _ => format!("\"item, {number}\",{number}\n"),
            };
        }
        let file = file("skip.csv", &content);
        let job = ImportPrices { file, skip: 2 };
        queue.add(&job).await.expect("added");
        app.settle().await;
        assert_eq!(queue.counts().await.expect("counts"), Default::default());
        let done = batches.find("import prices", &job.file).await;
        let done = done.expect("the table").expect("the batch");
        assert_eq!((done.items, done.skipped, done.runs), (1197, 2, 1));
        assert_eq!((done.state, done.percent), (BatchState::Done, Some(100)));
        let skipped = batches
            .skipped("import prices", &job.file)
            .await
            .expect("the table");
        assert_eq!(skipped[0].place, "line 7");
        assert!(
            skipped[0].error.contains("invalid digit"),
            "{}",
            skipped[0].error
        );
        assert_eq!(skipped[1].place, "line 700");
        let row = database.statement("select count(*) as n, sum(cents) as s from prices");
        let row = row.fetch_optional().await.expect("prices").expect("a row");
        assert_eq!(row.integer("n").expect("a number"), 1197);
        assert_eq!(
            row.integer("s").expect("a number"),
            (2..=1200).sum::<i64>() - 707
        );

        // The same again does nothing.
        queue.add(&job).await.expect("added");
        app.settle().await;
        let again = batches
            .find("import prices", &job.file)
            .await
            .expect("the table");
        assert_eq!(again, Some(done));
        let eve = app.as_user("eve").with_roles(["admin"]);
        let page = eve.get("/admin/-/batches").await.assert_status(200).text();
        assert!(
            page.contains("import prices") && page.contains("1197"),
            "{page}"
        );
    }

    #[scafra::test]
    async fn one_error_too_many_ends_the_batch(app: TestApp, queue: JobQueue, batches: Batches) {
        let mut content = "item,cents\n".to_owned();
        for number in 2..=1200 {
            content += if number > 600 { "torn,x\n" } else { "fine,1\n" };
        }
        let file = file("many.csv", &content);
        queue
            .add(&ImportPrices {
                file: file.clone(),
                skip: 20,
            })
            .await
            .expect("added");
        app.settle().await;
        let failed = queue
            .list(QueueState::Waiting, 5)
            .await
            .expect("jobs")
            .remove(0);
        let error = failed.last_error.expect("why");
        assert!(error.contains("more than 20 items failed"), "{error}");
        let batch = batches
            .find("import prices", &file)
            .await
            .expect("the table");
        let batch = batch.expect("the batch");
        assert_eq!((batch.state, batch.items), (BatchState::Failed, 500));
        assert!(batches
            .forget("import prices", &file)
            .await
            .expect("the table"));
        assert_eq!(
            batches
                .find("import prices", &file)
                .await
                .expect("the table"),
            None
        );
    }

    #[scafra::test]
    async fn a_batch_goes_on_where_it_stopped(batches: Batches) {
        let path = file("lines.txt", "a\r\nb\nc\n\ne");
        let seen = Mutex::new(Vec::new());
        let run = |fails: bool, path: String| {
            let seen = &seen;
            batches
                .batch("lines", 1)
                .chunk(2)
                .run(Lines::file(path), move |lines| async move {
                    if fails && lines.contains(&"c".to_owned()) {
                        return Err("it is dark".to_owned());
                    }
                    seen.lock().expect("a lock").extend(lines.to_vec());
                    Ok(())
                })
        };
        let error = run(true, path.clone()).await.expect_err("it is dark");
        assert_eq!(error.to_string(), "line 3 to line 4: it is dark");
        // Another file, under the same key.
        std::fs::write(&path, "x\n").expect("a file");
        let error = run(false, path.clone()).await.expect_err("another file");
        assert!(error.to_string().contains("use another key"), "{error}");
        std::fs::write(&path, "a\r\nb\nc\n\ne").expect("a file");
        let done = run(false, path.clone()).await.expect("done");
        assert_eq!((done.items, done.runs), (5, 3));
        assert_eq!(*seen.lock().expect("a lock"), ["a", "b", "c", "", "e"]);
    }

    #[scafra::test]
    async fn two_processes_share_nothing(batches: Batches) {
        let calls = AtomicUsize::new(0);
        let run = |wait: u64| {
            let calls = &calls;
            batches
                .batch("items", "x")
                .chunk(3)
                .run(Items::new(0..10), move |items| async move {
                    calls.fetch_add(items.len(), Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    Ok::<_, DataError>(())
                })
        };
        let (first, second) = tokio::join!(run(10), run(10));
        let first = first.expect("done");
        assert!(matches!(second, Err(BatchError::Running(_))) || second.is_ok());
        assert_eq!(
            (first.items, first.runs, calls.load(Ordering::SeqCst)),
            (10, 1, 10)
        );

        // Pages begin after the last row that was saved.
        let failed_once = AtomicUsize::new(0);
        let pages = || {
            let query = |after: Option<i64>, most: usize| async move {
                let after = after.unwrap_or(0);
                Ok::<_, DataError>((after + 1..=25).take(most).collect::<Vec<_>>())
            };
            Pages::by(|number: &i64| *number, query)
        };
        let run = || {
            let failed_once = &failed_once;
            batches
                .batch("pages", "x")
                .chunk(10)
                .run(pages(), move |rows| async move {
                    if rows[0] == 11 && failed_once.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(DataError::NotFound);
                    }
                    Ok(())
                })
        };
        run().await.expect_err("the first time");
        assert_eq!(run().await.expect("done").items, 25);
    }
}
