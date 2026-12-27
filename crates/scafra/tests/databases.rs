//! The same tests on each database that Scafra supports.
//!
//! SQLite needs nothing. The others run against a server:
//!
//! ```text
//! SCAFRA_TEST_DATABASE_URL=postgres://postgres@localhost/postgres \
//! SCAFRA_TEST_MYSQL_URL=mysql://root:root@localhost/test \
//!     cargo test -p scafra --features postgres,mysql,sqlite,chrono,jobs --test databases -- --include-ignored
//! ```

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use scafra::{
    data::{
        after_commit, record_queries, sqlx, BelongsTo, Driver, Isolation, Migrations, Operator,
        PoolOptions, TransactionOptions,
    },
    foundation::AppRuntime,
    prelude::*,
};
use serde::{Deserialize, Serialize};
use sqlx::types::chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Id)]
struct AccountId(i64);

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "accounts")]
struct Account {
    #[id]
    id: AccountId,
    owner: String,
    balance: i64,
    #[column(json)]
    labels: Vec<Label>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Label {
    name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum)]
#[serde(rename_all = "snake_case")]
enum Status {
    Open,
    PartlyPaid,
}

/// Has a version and times that the database keeps.
#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "invoices")]
struct Invoice {
    #[id(assigned)]
    #[search]
    id: i64,
    #[search]
    status: Status,
    #[search]
    amount: i64,
    #[search]
    note: Option<String>,
    #[version]
    version: i32,
    #[created_at]
    created: DateTime<Utc>,
    #[updated_at]
    updated: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "invoice_lines")]
struct Line {
    #[id]
    id: i64,
    #[belongs_to(Invoice)]
    invoice_id: i64,
    product: String,
}

fn invoice(id: i64, status: Status, amount: i64) -> Invoice {
    Invoice {
        id,
        status,
        amount,
        note: None,
        version: 1,
        created: DateTime::default(),
        updated: DateTime::default(),
    }
}

#[derive(Debug, PartialEq, Row)]
struct Total {
    accounts: i64,
    #[column(name = "sum")]
    balance: i64,
}

fn account(owner: &str, balance: i64) -> Account {
    Account {
        id: AccountId(0),
        owner: owner.to_owned(),
        balance,
        labels: vec![Label {
            name: "new".to_owned(),
        }],
    }
}

/// Work for the queue.
#[derive(Serialize, Deserialize)]
struct Paper(String);

impl scafra::jobs::QueuedJob for Paper {
    const NAME: &'static str = "paper";
}

/// Everything that does not depend on the database.
macro_rules! suite {
    ($database:ident, $driver:ty, $migrations:expr, $total:literal $(, $ignore:meta)?) => {
        use super::*;

        type Db = scafra::Db<$driver>;

        #[repository($database)]
        trait Accounts: Crud<Account, AccountId> {
            #[query("select * from accounts where owner = :owner")]
            async fn by_owner(&self, owner: &str) -> Result<Option<Account>, DataError>;

            #[query("select owner from accounts where balance >= :least order by owner")]
            async fn owners(&self, least: i64) -> Result<Vec<String>, DataError>;

            // One value that is used twice, with others around it.
            #[query(
                "select id from accounts where (owner = :owner or balance = :balance) and owner <> :not and :balance > 0 order by id desc"
            )]
            async fn either(
                &self,
                balance: i64,
                owner: &str,
                not: &str,
            ) -> Result<Vec<AccountId>, DataError>;

            #[query("select * from accounts where balance >= :least order by owner")]
            async fn rich(&self, least: i64, page: Page) -> Result<Slice<Account>, DataError>;

            #[query($total)]
            async fn total(&self) -> Result<Total, DataError>;

            #[query("update accounts set balance = balance + :amount where id = :id")]
            async fn add(&self, id: AccountId, amount: i64) -> Result<u64, DataError>;

            #[query("insert into log (entry) values (:entry)")]
            async fn log(&self, entry: &str) -> Result<(), DataError>;

            #[query("select count(*) from log")]
            async fn log_size(&self) -> Result<i64, DataError>;
        }

        #[allow(dead_code)]
        #[repository($database)]
        trait Invoices: Crud<Invoice, i64> {}

        #[allow(dead_code)]
        #[repository($database)]
        trait Lines: Crud<Line, i64> + ChildrenOf<Invoice, Line> {}

        struct Bank {
            accounts: AccountsSqlx,
        }

impl Bank {
    #[transactional]
    async fn transfer(&self, from: AccountId, to: AccountId, amount: i64) -> Result<(), DataError> {
        self.accounts.add(to, amount).await?;
        // The check in the database stops an overdraft after the first change.
        self.accounts.add(from, -amount).await?;
        self.record("transfer").await
    }

    #[transactional]
    async fn record(&self, entry: &str) -> Result<(), DataError> {
        self.accounts.log(entry).await
    }

    /// Calls a transactional method of the same type and then fails.
    #[transactional]
    async fn record_and_fail(&self) -> Result<(), DataError> {
        self.record("inner").await?;
        Err(DataError::NotFound)
    }

    #[transactional]
    async fn record_and_panic(&self) -> Result<(), DataError> {
        self.accounts.log("before the panic").await?;
        panic!("expected in this test");
    }

    #[transactional]
    async fn record_and_wait(&self) -> Result<(), DataError> {
        self.accounts.log("before the wait").await?;
        std::future::pending().await
    }

    #[transactional(nested)]
    async fn part(&self, entry: &str, fails: bool) -> Result<(), DataError> {
        self.accounts.log(entry).await?;
        if fails {
            self.accounts.insert(account("ada", -1)).await?;
        }
        Ok(())
    }

    /// The part in the middle fails, and the others are still saved.
    #[transactional]
    async fn three_parts(&self) -> Result<(), DataError> {
        self.part("first", false).await?;
        assert!(self.part("second", true).await.is_err());
        self.part("third", false).await
    }

    /// The first statement of the transaction is inside the part.
    #[transactional]
    async fn only_a_part(&self) -> Result<(), DataError> {
        assert!(self.part("lost", true).await.is_err());
        self.accounts.log("kept").await
    }

    #[transactional(read_only)]
    async fn write_in_a_reader(&self) -> Result<(), DataError> {
        self.accounts.log_size().await?;
        self.accounts.log("not allowed").await
    }

    #[transactional(timeout = "100ms")]
    async fn too_slow(&self) -> Result<(), DataError> {
        self.accounts.log("too slow").await?;
        tokio::time::sleep(Duration::from_secs(20)).await;
        Ok(())
    }

    #[transactional(isolation = serializable)]
    async fn log_if_empty(&self, both: &tokio::sync::Barrier) -> Result<(), DataError> {
        let empty = self.accounts.log_size().await? == 0;
        // Only waits when both can be here at the same time.
        let _ = tokio::time::timeout(Duration::from_millis(300), both.wait()).await;
        if empty {
            self.accounts.log("the only one").await?;
        }
        Ok(())
    }

    #[transactional]
    async fn asks_for_more_than_it_gets(&self) -> Result<(), DataError> {
        self.log_if_empty(&tokio::sync::Barrier::new(1)).await
    }

    #[transactional]
    async fn ignore_an_inner_error(&self) -> Result<(), DataError> {
        self.accounts.log("lost").await?;
        let _ = self.record_and_fail().await;
        Ok(())
    }

    #[transactional]
    async fn ignore_a_database_error(&self, owner: &str) -> Result<(), DataError> {
        let _ = self.accounts.insert(account(owner, 1)).await;
        Ok(())
    }
}

        async fn bank() -> (Bank, Db) {
            let database = empty_database(5).await;
            Migrations::new($migrations)
                .run(database.pool())
                .await
                .unwrap();
            (
                Bank {
                    accounts: AccountsSqlx::new(database.clone()),
                },
                database,
            )
        }

#[tokio::test]
$(#[$ignore])?
async fn a_repository_saves_finds_changes_and_deletes() {
    let (Bank { accounts }, _) = bank().await;
    let ada = accounts.insert(account("ada", 10)).await.unwrap();
    assert_eq!(accounts.find(&ada.id).await.unwrap(), Some(ada.clone()));
    assert_eq!(ada.labels[0].name, "new");

    let changed = Account {
        balance: 25,
        labels: Vec::new(),
        ..ada.clone()
    };
    assert_eq!(accounts.update(&changed).await.unwrap(), changed);
    let missing = Account {
        id: AccountId(999),
        ..changed
    };
    assert!(matches!(
        accounts.update(&missing).await,
        Err(DataError::NotFound)
    ));

    assert!(accounts.delete(&ada.id).await.unwrap());
    assert!(!accounts.delete(&ada.id).await.unwrap());
    assert_eq!(accounts.find(&ada.id).await.unwrap(), None);
    assert!(matches!(
        accounts.get(&ada.id).await,
        Err(DataError::NotFound)
    ));
}

#[tokio::test]
$(#[$ignore])?
async fn pages_and_written_queries_return_their_types() {
    let (Bank { accounts }, _) = bank().await;
    for (owner, balance) in [("cy", 30), ("ada", 10), ("bo", 20)] {
        accounts.insert(account(owner, balance)).await.unwrap();
    }
    let first = accounts.list(Page::new(0, 2)).await.unwrap();
    assert_eq!((first.items.len(), first.has_next), (2, true));
    let last = accounts.list(Page::new(1, 2)).await.unwrap();
    assert_eq!((last.items.len(), last.has_next), (1, false));

    let rich = accounts.rich(20, Page::new(0, 1)).await.unwrap();
    assert_eq!((rich.items[0].owner.as_str(), rich.has_next), ("bo", true));
    assert_eq!(accounts.owners(20).await.unwrap(), ["bo", "cy"]);
    assert_eq!(accounts.by_owner("nobody").await.unwrap(), None);
    assert_eq!(
        accounts.either(30, "ada", "bo").await.unwrap(),
        [AccountId(2), AccountId(1)]
    );
    let many = [AccountId(1), AccountId(2), AccountId(77)];
    assert_eq!(accounts.find_many(&many).await.unwrap().len(), 2);
    assert!(accounts.find_many(&[]).await.unwrap().is_empty());
    assert_eq!(
        accounts.total().await.unwrap(),
        Total {
            accounts: 3,
            balance: 60
        }
    );
    assert_eq!(accounts.add(AccountId(77), 1).await.unwrap(), 0);
    // Text with SQL in it stays text.
    let quoted = accounts.by_owner("' or 1 = 1 --").await.unwrap();
    assert_eq!(quoted, None);
    assert_eq!(accounts.count().await.unwrap(), 3);
}

#[tokio::test]
$(#[$ignore])?
async fn errors_from_the_database_have_a_meaning() {
    let (Bank { accounts }, _) = bank().await;
    accounts.insert(account("ada", 1)).await.unwrap();
    let conflict = accounts.insert(account("ada", 1)).await.unwrap_err();
    assert!(matches!(&conflict, DataError::Conflict { .. }));
    assert_eq!(conflict.problem().status, 409);
    let invalid = accounts.insert(account("bo", -1)).await.unwrap_err();
    assert!(matches!(&invalid, DataError::InvalidValue { .. }));
    // Names of tables and constraints are not for the client.
    assert!(!format!("{:?}", invalid.problem()).contains("accounts"));
}

#[tokio::test]
$(#[$ignore])?
async fn a_transaction_commits_on_ok_and_rolls_back_on_err() {
    let (bank, _) = bank().await;
    let ada = bank.accounts.insert(account("ada", 10)).await.unwrap().id;
    let bo = bank.accounts.insert(account("bo", 0)).await.unwrap().id;

    bank.transfer(ada, bo, 4).await.unwrap();
    assert_eq!(bank.accounts.get(&bo).await.unwrap().balance, 4);
    assert_eq!(bank.accounts.log_size().await.unwrap(), 1);

    assert!(bank.transfer(ada, bo, 100).await.is_err());
    assert_eq!(bank.accounts.get(&bo).await.unwrap().balance, 4);
    assert_eq!(bank.accounts.log_size().await.unwrap(), 1);
}

#[tokio::test]
$(#[$ignore])?
async fn a_panic_and_a_cancelled_call_roll_back() {
    let (bank, database) = bank().await;
    let bank = Arc::new(bank);
    let task = tokio::spawn({
        let bank = Arc::clone(&bank);
        async move { bank.record_and_panic().await }
    });
    assert!(task.await.unwrap_err().is_panic());

    let waiting = tokio::time::timeout(Duration::from_millis(200), bank.record_and_wait()).await;
    assert!(waiting.is_err());

    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);
    // Every connection can be used again.
    for _ in 0..10 {
        bank.record("after").await.unwrap();
    }
    assert_eq!(bank.accounts.log_size().await.unwrap(), 10);
    assert!(database.pool().size() <= 5);
}

#[tokio::test]
$(#[$ignore])?
async fn connections_are_passed_on_and_still_belong_to_the_pool() {
    let (bank, database) = bank().await;
    let bank = Arc::new(bank);
    let pool = database.pool().clone();
    let most = pool.options().get_max_connections();
    // Statements, transactions, failures and calls that are given up, all for
    // the same few connections, while somebody uses the pool directly.
    let mut work = tokio::task::JoinSet::new();
    for number in 0..120_u32 {
        let bank = Arc::clone(&bank);
        work.spawn(async move {
            for _ in 0..5 {
                match number % 4 {
                    0 => {
                        let give_up = Duration::from_micros(u64::from(number) * 7);
                        let _ = tokio::time::timeout(give_up, bank.accounts.log_size()).await;
                    }
                    1 => assert!(bank.accounts.get(&AccountId(-1)).await.is_err()),
                    2 => bank.record("busy").await.unwrap(),
                    _ => {
                        bank.accounts.log_size().await.unwrap();
                    }
                }
            }
        });
    }
    for _ in 0..10 {
        let direct = tokio::time::timeout(Duration::from_secs(4), pool.acquire()).await;
        assert!(direct.expect("the pool has its turn").is_ok());
    }
    while let Some(done) = work.join_next().await {
        done.unwrap();
    }
    assert_eq!(bank.accounts.log_size().await.unwrap(), 150);
    assert!(pool.size() <= most);
    // All of them can be had at once, so none is lost.
    let mut all = Vec::new();
    for _ in 0..most {
        all.push(database.acquire().await.unwrap());
    }
    drop(all);
    // The pool closes when every connection is back.
    tokio::time::timeout(Duration::from_secs(5), pool.close()).await.unwrap();
    assert!(bank.accounts.log_size().await.is_err());
}

#[tokio::test]
$(#[$ignore])?
async fn three_instances_and_a_lock_in_the_database_give_one_run() {
    use scafra::{
        clock::TestClock,
        jobs::{self, DatabaseLock, Job, JobLock, JobSpec, Schedule},
    };
    let (_, database) = bank().await;
    database
        .library_table("scafra_jobs", jobs::TABLE, true)
        .await
        .unwrap();
    let time = TestClock::new();
    let runs = Arc::new(AtomicU32::new(0));
    let instances = [(); 3].map(|()| {
        let jobs = scafra_jobs::Jobs::new(time.clock(), &Default::default());
        let (runs, lock) = (Arc::clone(&runs), DatabaseLock::new(database.clone()));
        let spec = JobSpec {
            name: "invoices".to_owned(),
            schedule: Schedule::cron("0 * * * *", "UTC").unwrap(),
            overlap: jobs::Overlap::Skip,
            missed: jobs::Missed::Once,
        };
        let work = move || -> scafra::core::HookFuture {
            let runs = Arc::clone(&runs);
            Box::pin(async move {
                runs.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(())
            })
        };
        jobs.add(Job::new(spec, work).with_lock(Arc::new(lock) as Arc<dyn JobLock>));
        jobs.start();
        jobs
    });
    for run in 1..=3 {
        for jobs in &instances {
            jobs.settled().await;
        }
        time.advance(Duration::from_secs(3600));
        for jobs in &instances {
            jobs.settled().await;
        }
        assert_eq!(runs.load(Ordering::SeqCst), run);
    }
    let lock = DatabaseLock::new(database);
    assert!(lock.not_before("invoices").await.unwrap().is_some());
    assert_eq!(lock.not_before("other").await.unwrap(), None);
}

#[tokio::test]
$(#[$ignore])?
async fn a_job_survives_the_process_that_ran_it() {
    use scafra::{
        clock::TestClock,
        data::Dialect,
        jobs::{Queue, QueueLimits, QueueOptions, QueueSpec, QueueState, QUEUE_TABLE},
    };
    let (_, database) = bank().await;
    let text = if database.dialect() == Dialect::MySql { "longtext" } else { "text" };
    let table = QUEUE_TABLE.replace("{text}", text);
    database.library_table("scafra_queue", &table, true).await.unwrap();
    let time = TestClock::new();
    let limits = QueueLimits {
        concurrency: 1,
        retries: 1,
        retry_delay: Duration::from_secs(60),
        poll: Duration::from_millis(20),
    };
    let done = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let instance = |hangs: bool| {
        let queue = Queue::new(database.clone(), time.clock(), limits, &Default::default());
        let done = Arc::clone(&done);
        assert!(queue.handle(QueueSpec::default(), move |job: Arc<Paper>| {
            let done = Arc::clone(&done);
            Box::pin(async move {
                if hangs {
                    std::future::pending::<()>().await;
                }
                done.lock().unwrap().push(job.0.clone());
                if job.0 == "torn" { Err("it is torn".into()) } else { Ok(()) }
            })
        }));
        queue
    };
    let settle = |queue: Queue<$driver>| async move {
        while queue.is_busy().await.unwrap() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };

    let first = instance(true);
    let id = first.add(&Paper("letter".into())).await.unwrap();
    // Added in a transaction that is undone.
    let undone: Result<(), DataError> = scafra::data::unit_of_work(async {
        first.add(&Paper("never".into())).await?;
        Err(DataError::NotFound)
    })
    .await;
    assert!(undone.is_err());
    first.start();
    while first.counts().await.unwrap().running == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    first.add_with(&Paper("low".into()), QueueOptions::new().priority(-1)).await.unwrap();
    first.add_with(&Paper("high".into()), QueueOptions::new().priority(5)).await.unwrap();
    let later = QueueOptions::new().delay(Duration::from_secs(3600));
    let later = first.add_with(&Paper("later".into()), later).await.unwrap();

    // The first one says nothing more, as when its machine is gone.
    let second = instance(false);
    let taken = second.find(&id).await.unwrap().unwrap();
    assert_eq!((taken.state, taken.attempts), (QueueState::Running, 1));
    time.advance(Duration::from_secs(31));
    second.start();
    settle(second.clone()).await;
    assert_eq!(*done.lock().unwrap(), ["high", "letter", "low"]);
    assert_eq!(second.find(&id).await.unwrap(), None);

    // One retry, after a minute. Then it waits for a person.
    done.lock().unwrap().clear();
    let torn = second.add(&Paper("torn".into())).await.unwrap();
    settle(second.clone()).await;
    let state = second.find(&torn).await.unwrap().unwrap();
    assert_eq!((state.state, state.attempts), (QueueState::Waiting, 1));
    time.advance(Duration::from_secs(61));
    settle(second.clone()).await;
    let state = second.find(&torn).await.unwrap().unwrap();
    assert_eq!((state.state, state.attempts), (QueueState::Failed, 2));
    assert_eq!(state.last_error.as_deref(), Some("it is torn"));
    assert_eq!(done.lock().unwrap().len(), 2);
    assert!(second.retry(&torn).await.unwrap());
    settle(second.clone()).await;
    assert_eq!(done.lock().unwrap().len(), 3);

    let changed = QueueOptions::new().delay(Duration::from_secs(1800)).priority(7);
    assert!(second.change(&later, changed).await.unwrap());
    let waiting = second.find(&later).await.unwrap().unwrap();
    assert_eq!(waiting.priority, 7);
    let left = waiting.run_at.duration_since(time.now()).unwrap();
    assert!(left <= Duration::from_secs(1800) && left > Duration::from_secs(1799));
    assert!(second.cancel(&later).await.unwrap());
    assert!(!second.change(&later, changed).await.unwrap());
    assert!(!second.cancel(&later).await.unwrap());
    time.advance(Duration::from_secs(7200));
    settle(second.clone()).await;
    assert!(!done.lock().unwrap().contains(&"later".to_owned()));
}

#[tokio::test]
$(#[$ignore])?
async fn jobs_in_a_flow_wait_for_each_other() {
    use scafra::{
        clock::TestClock,
        data::Dialect,
        jobs::{
            Flow, FlowState, Queue, QueueLimits, QueueOptions, QueueSpec, QueueState,
            FLOW_TABLE, QUEUE_TABLE,
        },
    };
    let (_, database) = bank().await;
    let text = if database.dialect() == Dialect::MySql { "longtext" } else { "text" };
    for (name, table) in [("scafra_queue", QUEUE_TABLE), ("scafra_queue_flows", FLOW_TABLE)] {
        database.library_table(name, &table.replace("{text}", text), true).await.unwrap();
    }
    let time = TestClock::new();
    let limits = QueueLimits {
        concurrency: 8,
        retries: 0,
        retry_delay: Duration::from_secs(1),
        poll: Duration::from_millis(20),
    };
    let done = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let is_torn = Arc::new(AtomicBool::new(true));
    // Two instances finish the jobs of one group at the same time.
    let instances = [(); 2].map(|()| {
        let queue = Queue::new(database.clone(), time.clock(), limits, &Default::default());
        let (done, is_torn) = (Arc::clone(&done), Arc::clone(&is_torn));
        queue.handle(QueueSpec::default(), move |job: Arc<Paper>| {
            let (done, is_torn) = (Arc::clone(&done), Arc::clone(&is_torn));
            Box::pin(async move {
                if job.0 == "torn" && is_torn.load(Ordering::SeqCst) {
                    return Err("it is torn".into());
                }
                done.lock().unwrap().push(job.0.clone());
                Ok(())
            })
        });
        queue.start();
        queue
    });
    let queue = &instances[0];
    let settle = || async {
        for _ in 0..3 {
            for queue in &instances {
                while queue.is_busy().await.unwrap() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        }
    };
    let paper = |text: &str| Paper(text.to_owned());
    let group = |name: &str, count: usize| {
        (0..count).map(|number| Paper(format!("{name}{number}"))).collect::<Vec<_>>()
    };
    let take = || std::mem::take(&mut *done.lock().unwrap());

    let flow = Flow::new("letters")
        .then(&paper("begin"))
        .then_all(group("letter", 60))
        .then_all(Vec::<Paper>::new())
        .then(&paper("end"))
        .and(&paper("end"));
    let id = queue.start_flow(flow).await.unwrap();
    settle().await;
    let order = take();
    assert_eq!(order.len(), 63);
    assert_eq!((&*order[0], &*order[61], &*order[62]), ("begin", "end", "end"));
    let report = queue.find_flow(&id).await.unwrap().unwrap();
    assert_eq!((report.state, report.done, report.total), (FlowState::Done, 63, 63));
    assert_eq!((report.step, report.steps, report.percent()), (3, 3, 100));

    // A job that is given up stops what comes after it, and somebody is told.
    let flow = Flow::new("torn")
        .then_all([paper("torn"), paper("whole")])
        .then(&paper("after"))
        .on_failure(&paper("sorry"));
    let id = queue.start_flow(flow).await.unwrap();
    settle().await;
    let mut order = take();
    order.sort();
    assert_eq!(order, ["sorry", "whole"]);
    let report = queue.find_flow(&id).await.unwrap().unwrap();
    assert_eq!((report.state, report.done), (FlowState::Failed, 1));
    assert_eq!(report.last_error.as_deref(), Some("it is torn"));
    let counts = queue.counts().await.unwrap();
    assert_eq!((counts.failed, counts.held, counts.waiting), (1, 1, 0));
    let held = queue.list(QueueState::Held, 9).await.unwrap().remove(0);
    assert!(!queue.retry(&held.id).await.unwrap() && !queue.cancel(&held.id).await.unwrap());

    is_torn.store(false, Ordering::SeqCst);
    assert_eq!(queue.retry_flow(&id).await.unwrap(), 1);
    settle().await;
    assert_eq!(take(), ["torn", "after"]);
    let report = queue.find_flow(&id).await.unwrap().unwrap();
    assert_eq!(report.state, FlowState::Done);

    // Without the job that failed, and then not at all.
    is_torn.store(true, Ordering::SeqCst);
    let flow = || Flow::new("torn").then(&paper("torn")).then(&paper("after"));
    let id = queue.start_flow(flow()).await.unwrap();
    settle().await;
    let failed = queue.list(QueueState::Failed, 9).await.unwrap().remove(0);
    assert!(queue.cancel(&failed.id).await.unwrap());
    settle().await;
    assert_eq!(take(), ["after"]);
    let report = queue.find_flow(&id).await.unwrap().unwrap();
    assert_eq!(report.state, FlowState::Done);
    let id = queue.start_flow(flow()).await.unwrap();
    settle().await;
    assert!(queue.cancel_flow(&id).await.unwrap());
    assert!(!queue.cancel_flow(&id).await.unwrap());
    assert_eq!(queue.retry_failed(None).await.unwrap(), 0);
    assert_eq!(queue.counts().await.unwrap(), Default::default());

    // Undone with the transaction that it is in.
    let undone: Result<(), DataError> = scafra::data::unit_of_work(async {
        queue.start_flow(flow()).await?;
        Err(DataError::NotFound)
    })
    .await;
    assert!(undone.is_err());
    let nothing = queue.start_flow(Flow::new("nothing")).await.unwrap();
    let report = queue.find_flow(&nothing).await.unwrap().unwrap();
    assert_eq!((report.state, report.percent()), (FlowState::Done, 100));
    assert_eq!(queue.flows(9).await.unwrap().len(), 5);
    time.advance(Duration::from_secs(8 * 24 * 3600));
    queue.start_flow(Flow::new("nothing")).await.unwrap();
    assert_eq!(queue.flows(9).await.unwrap().len(), 1);

    // One job for one key, until it is done.
    let later = QueueOptions::new().delay(Duration::from_secs(60));
    assert!(queue.add_once(&paper("a"), "a", later).await.unwrap().is_some());
    assert!(queue.add_once(&paper("b"), "a", later).await.unwrap().is_none());
    assert!(queue.add_once(&paper("c"), "c", later).await.unwrap().is_some());
    time.advance(Duration::from_secs(61));
    settle().await;
    let mut order = take();
    order.sort();
    assert_eq!(order, ["a", "c"]);
    let once = QueueOptions::new();
    assert!(queue.add_once(&paper("torn"), "a", once).await.unwrap().is_some());
    settle().await;
    assert_eq!(queue.counts().await.unwrap().failed, 1);
    assert!(queue.add_once(&paper("new"), "a", once).await.unwrap().is_some());
    settle().await;
    assert_eq!(take(), ["new"]);
}

#[tokio::test]
$(#[$ignore])?
async fn calls_inside_the_same_type_join_the_transaction() {
    let (bank, _) = bank().await;
    assert!(matches!(
        bank.record_and_fail().await,
        Err(DataError::NotFound)
    ));
    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);

    // An inner failure cannot be hidden: nothing is saved, and the caller is told.
    assert!(matches!(
        bank.ignore_an_inner_error().await,
        Err(DataError::RolledBack)
    ));
    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);
    bank.accounts.insert(account("ada", 1)).await.unwrap();
    assert!(matches!(
        bank.ignore_a_database_error("ada").await,
        Err(DataError::RolledBack)
    ));
}

#[tokio::test]
$(#[$ignore])?
async fn a_transaction_can_be_controlled_directly() {
    let (bank, database) = bank().await;
    let transaction = database.begin().await.unwrap();
    transaction.scope(bank.accounts.log("kept")).await.unwrap();
    // Others do not see it yet.
    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);
    transaction.commit().await.unwrap();
    assert_eq!(bank.accounts.log_size().await.unwrap(), 1);

    let transaction = database.begin().await.unwrap();
    transaction
        .scope(bank.accounts.log("undone"))
        .await
        .unwrap();
    transaction.rollback().await;
    {
        let transaction = database.begin().await.unwrap();
        transaction
            .scope(async {
                // SQLx itself takes part through `acquire`.
                let mut connection = database.acquire().await.unwrap();
                sqlx::query("insert into log values ('dropped')")
                    .execute(&mut *connection)
                    .await
                    .unwrap();
            })
            .await;
    }
    assert_eq!(bank.accounts.log_size().await.unwrap(), 1);
}

#[tokio::test]
$(#[$ignore])?
async fn instances_that_start_together_run_each_migration_once() {
    let database = empty_database(5).await;
    let migrations = Arc::new(Migrations::new($migrations));
    let status = migrations.status(database.pool()).await.unwrap();
    assert_eq!(status.pending, [1, 2, 3, 4]);
    assert!(migrations.require_current(database.pool()).await.is_err());

    // The second migration fails when it runs twice.
    let mut instances = Vec::new();
    for _ in 0..4 {
        let (migrations, database) = (Arc::clone(&migrations), database.clone());
        instances.push(tokio::spawn(async move {
            migrations.run(database.pool()).await
        }));
    }
    for instance in instances {
        instance.await.unwrap().unwrap();
    }
    migrations.require_current(database.pool()).await.unwrap();

    let edited = Migrations::new(&[(1, "accounts", "select 1")]);
    let error = edited.require_current(database.pool()).await.unwrap_err();
    assert!(error.to_string().contains("edited"), "{error}");

    // The file that would fail twice shows that everything was deleted.
    migrations.reset(database.pool()).await.unwrap();
    migrations.require_current(database.pool()).await.unwrap();
}

#[tokio::test]
$(#[$ignore])?
async fn a_closed_database_affects_readiness_and_metrics_exist() {
    let database = empty_database(2).await;
    let runtime = AppRuntime::default();
    database.observe(&runtime, "database");
    let (name, check) = runtime.health_checks().remove(0);
    assert_eq!(name, "database");
    assert!(check().await);
    let metrics = runtime.metrics().render();
    assert!(metrics.contains("db_client_connection_max"), "{metrics}");

    database.pool().close().await;
    assert!(!check().await);
    // Liveness does not look at health checks at all.
    assert!(runtime.is_accepting());
}

#[tokio::test]
$(#[$ignore])?
async fn a_nested_part_can_fail_on_its_own() {
    let (bank, _) = bank().await;
    bank.three_parts().await.unwrap();
    assert_eq!(bank.accounts.log_size().await.unwrap(), 2);
    bank.only_a_part().await.unwrap();
    assert_eq!(bank.accounts.log_size().await.unwrap(), 3);
    // Outside a transaction the part is a transaction itself.
    assert!(bank.part("lost", true).await.is_err());
    assert_eq!(bank.accounts.log_size().await.unwrap(), 3);
}

#[tokio::test]
$(#[$ignore])?
async fn a_read_only_transaction_cannot_change_anything() {
    let (bank, _) = bank().await;
    assert!(bank.write_in_a_reader().await.is_err());
    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);
    // The connections can write again afterwards.
    for _ in 0..6 {
        bank.record("after").await.unwrap();
    }
}

#[tokio::test]
$(#[$ignore])?
async fn a_transaction_that_takes_too_long_is_rolled_back() {
    let (bank, _) = bank().await;
    let started = std::time::Instant::now();
    assert!(matches!(bank.too_slow().await, Err(DataError::TimedOut)));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(bank.accounts.log_size().await.unwrap(), 0);
}

#[tokio::test]
$(#[$ignore])?
async fn serializable_transactions_do_not_mix() {
    let (bank, _) = bank().await;
    let both = tokio::sync::Barrier::new(2);
    let (first, second) = tokio::join!(bank.log_if_empty(&both), bank.log_if_empty(&both));
    // Without isolation both would see an empty log and write to it.
    assert_eq!(bank.accounts.log_size().await.unwrap(), 1);
    for result in [first, second] {
        assert!(result.map_or_else(|error| error.is_retryable(), |()| true));
    }
    assert!(matches!(
        bank.asks_for_more_than_it_gets().await,
        Err(DataError::WeakerIsolation)
    ));
}

#[tokio::test]
$(#[$ignore])?
async fn an_old_version_is_a_conflict_and_times_are_kept() {
    let (_, database) = bank().await;
    let invoices = InvoicesSqlx::new(database);
    let first = invoices.insert(invoice(7, Status::Open, 100)).await.unwrap();
    assert_eq!((first.id, first.version, first.status), (7, 1, Status::Open));
    let age = Utc::now() - first.created;
    assert!(age.num_minutes().abs() < 2, "{age}");

    tokio::time::sleep(Duration::from_millis(20)).await;
    let second = invoices
        .update(&Invoice {
            status: Status::PartlyPaid,
            ..first.clone()
        })
        .await
        .unwrap();
    assert_eq!((second.version, second.status), (2, Status::PartlyPaid));
    assert_eq!(second.created, first.created);
    assert!(second.updated > first.updated);

    let error = invoices.update(&first).await.unwrap_err();
    assert!(matches!(error, DataError::Stale), "{error}");
    let problem = error.problem();
    assert_eq!((problem.status, problem.code.as_str()), (409, "stale_version"));
    let missing = Invoice { id: 8, ..second };
    assert!(matches!(
        invoices.update(&missing).await,
        Err(DataError::NotFound)
    ));
}

#[tokio::test]
$(#[$ignore])?
async fn a_hundred_parents_and_their_children_take_two_queries() {
    let (_, database) = bank().await;
    let (invoices, lines) = (
        InvoicesSqlx::new(database.clone()),
        LinesSqlx::new(database.clone()),
    );
    database.begin().await.unwrap().rollback().await;
    for id in 1..=100 {
        invoices.insert(invoice(id, Status::Open, id)).await.unwrap();
        for number in 0..id % 3 {
            let line = Line {
                id: 0,
                invoice_id: id,
                product: format!("product {number}"),
            };
            lines.insert(line).await.unwrap();
        }
    }
    let ((found, mut children), queries) = record_queries(async {
        let found = invoices.list(Page::new(0, 100)).await.unwrap().items;
        let children = lines.children_of(&found).await.unwrap();
        (found, children)
    })
    .await;
    assert_eq!((found.len(), queries.len()), (100, 2), "{queries:?}");
    for invoice in &found {
        let expected = usize::try_from(invoice.id % 3).unwrap();
        assert_eq!(children.of(&invoice.id).len(), expected);
        let own = children.take(&invoice.id);
        assert!(own.iter().all(|line| line.parent_id() == invoice.id()));
    }
}

#[tokio::test]
$(#[$ignore])?
async fn a_client_can_filter_and_sort_on_chosen_fields() {
    let (_, database) = bank().await;
    let invoices = InvoicesSqlx::new(database);
    for (id, status, amount, note) in [
        (1, Status::Open, 50, None),
        (2, Status::PartlyPaid, 10, Some("100% done")),
        (3, Status::Open, 30, Some("100 done")),
        (4, Status::Open, 30, None),
    ] {
        let note = note.map(str::to_owned);
        let new = Invoice { note, ..invoice(id, status, amount) };
        invoices.insert(new).await.unwrap();
    }
    let ids = |search: Search<Invoice>| {
        let invoices = &invoices;
        async move {
            let slice = invoices.search(&search).await.unwrap();
            let ids = slice.items.iter().map(|invoice| invoice.id).collect::<Vec<_>>();
            (ids, slice.has_next)
        }
    };
    let open = Search::<Invoice>::new()
        .filter("status", Operator::Equal, "open")
        .unwrap();
    let sorted = open.clone().sorted("-amount,-id").unwrap();
    assert_eq!(ids(sorted.clone()).await, (vec![1, 4, 3], false));
    assert_eq!(ids(sorted.with_page(Page::new(1, 1))).await, (vec![4], true));
    let less = open.filter("amount", Operator::Less, "50").unwrap();
    assert_eq!(ids(less).await.0, [3, 4]);
    // The percent sign is text and not a wildcard.
    let text = Search::new().filter("note", Operator::Contains, "0% D").unwrap();
    let found = ids(text).await.0;
    assert!(found.is_empty() || found == [2], "{found:?}");
    assert_eq!(ids(Search::new()).await.0, [1, 2, 3, 4]);
}

#[tokio::test]
$(#[$ignore])?
async fn work_for_after_the_commit_is_dropped_with_a_rollback() {
    let (bank, database) = bank().await;
    let count = Arc::new(AtomicU32::new(0));
    let add = |amount: u32| {
        let count = Arc::clone(&count);
        after_commit(async move {
            count.fetch_add(amount, Ordering::SeqCst);
        })
    };
    let result = scafra::data::unit_of_work(async {
        bank.accounts.log("saved").await?;
        add(1).await;
        let _ = scafra::data::nested(async {
            add(10).await;
            Err::<(), _>(DataError::NotFound)
        })
        .await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        Ok::<_, DataError>(())
    })
    .await;
    assert!(result.is_ok());
    assert_eq!(count.load(Ordering::SeqCst), 1);

    let _ = scafra::data::unit_of_work(async {
        add(100).await;
        Err::<(), _>(DataError::NotFound)
    })
    .await;
    assert_eq!(count.load(Ordering::SeqCst), 1);
    add(1000).await;
    assert_eq!(count.load(Ordering::SeqCst), 1001);

    let options = TransactionOptions::new().isolation(Isolation::Serializable);
    let transaction = database.begin_with(options).await.unwrap();
    transaction.scope(add(5)).await;
    transaction.commit().await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1006);
}
    };
}

fn unique_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "scafra_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn options(connections: u32) -> PoolOptions {
    PoolOptions {
        max_connections: connections,
        acquire_timeout: Duration::from_secs(2),
        ..PoolOptions::default()
    }
}

async fn run_on_server<D: Driver>(url: &str, sql: String) {
    let admin = scafra::Db::<D>::connect(url, &PoolOptions::default())
        .await
        .unwrap();
    let mut connection = admin.acquire().await.unwrap();
    D::batch(
        &mut connection,
        sqlx::SqlSafeStr::into_sql_str(sqlx::AssertSqlSafe(sql)),
    )
    .await
    .unwrap();
}

mod postgres {
    /// An empty schema for each test, so tests can run at the same time.
    async fn empty_database(connections: u32) -> Db {
        let url = std::env::var("SCAFRA_TEST_DATABASE_URL")
            .expect("SCAFRA_TEST_DATABASE_URL points to a PostgreSQL server");
        let schema = unique_name();
        run_on_server::<sqlx::Postgres>(&url, format!("create schema {schema}")).await;
        let separator = if url.contains('?') { '&' } else { '?' };
        let url = format!("{url}{separator}options[search_path]={schema}");
        Db::connect(&url, &options(connections)).await.unwrap()
    }

    suite!(
        postgres,
        sqlx::Postgres,
        &[
            (
                1,
                "accounts",
                "create table accounts (
                    id bigint generated always as identity primary key,
                    owner text not null unique,
                    balance bigint not null check (balance >= 0),
                    labels jsonb not null default '[]'
                )",
            ),
            (2, "log", "create table log (entry text not null)"),
            (
                3,
                "invoices",
                "create table invoices (
                    id bigint primary key,
                    status text not null,
                    amount bigint not null,
                    note text,
                    version integer not null,
                    created timestamptz not null,
                    updated timestamptz not null
                )",
            ),
            (
                4,
                "lines",
                "create table invoice_lines (
                    id bigint generated always as identity primary key,
                    invoice_id bigint not null references invoices (id),
                    product text not null
                )",
            ),
        ],
        "select count(*) as accounts, coalesce(sum(balance), 0)::bigint as sum from accounts",
        ignore = "needs PostgreSQL"
    );
}

mod mysql {
    async fn empty_database(connections: u32) -> Db {
        let url = std::env::var("SCAFRA_TEST_MYSQL_URL")
            .expect("SCAFRA_TEST_MYSQL_URL points to a MySQL server");
        let name = unique_name();
        run_on_server::<sqlx::MySql>(&url, format!("create database {name}")).await;
        let (server, _) = url.rsplit_once('/').unwrap();
        Db::connect(&format!("{server}/{name}"), &options(connections))
            .await
            .unwrap()
    }

    suite!(
        mysql,
        sqlx::MySql,
        &[
            (
                1,
                "accounts",
                "create table accounts (
                    id bigint not null auto_increment primary key,
                    owner varchar(100) not null unique,
                    balance bigint not null check (balance >= 0),
                    labels json not null
                )",
            ),
            (2, "log", "create table log (entry text not null)"),
            (
                3,
                "invoices",
                "create table invoices (
                    id bigint primary key,
                    status varchar(20) not null,
                    amount bigint not null,
                    note text,
                    version integer not null,
                    created timestamp(6) not null,
                    updated timestamp(6) not null
                )",
            ),
            (
                4,
                "lines",
                "create table invoice_lines (
                    id bigint not null auto_increment primary key,
                    invoice_id bigint not null references invoices (id),
                    product text not null
                )",
            ),
        ],
        "select count(*) as accounts, cast(coalesce(sum(balance), 0) as signed) as sum from accounts",
        ignore = "needs MySQL"
    );
}

mod sqlite {
    async fn empty_database(connections: u32) -> Db {
        let path = std::env::temp_dir().join(format!("{}.db", unique_name()));
        let url = format!("sqlite://{}", path.display());
        // A writer waits for the others up to the busy timeout, which is the
        // acquire timeout. Two seconds are too few for many writers on the
        // slower disks of Windows.
        let options = PoolOptions {
            acquire_timeout: Duration::from_secs(10),
            ..options(connections)
        };
        Db::connect(&url, &options).await.unwrap()
    }

    suite!(
        sqlite,
        sqlx::Sqlite,
        &[
            (
                1,
                "accounts",
                "create table accounts (
                    id integer primary key,
                    owner text not null unique,
                    balance integer not null check (balance >= 0),
                    labels text not null default '[]'
                )",
            ),
            (2, "log", "create table log (entry text not null)"),
            (
                3,
                "invoices",
                "create table invoices (
                    id integer primary key,
                    status text not null,
                    amount integer not null,
                    note text,
                    version integer not null,
                    created text not null,
                    updated text not null
                )",
            ),
            (
                4,
                "lines",
                "create table invoice_lines (
                    id integer primary key,
                    invoice_id integer not null references invoices (id),
                    product text not null
                )",
            ),
        ],
        "select count(*) as accounts, coalesce(sum(balance), 0) as sum from accounts"
    );
}
