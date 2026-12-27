//! A customer cannot read or change the rows of another one, in each of the
//! three ways to keep them apart. Run it like `databases.rs`.

use scafra::{
    data::{
        sqlx, ChildrenOf, Driver, Migrations, Operator, PoolOptions, Tenant, TransactionOptions,
    },
    prelude::*,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Entity)]
#[entity(table = "notes")]
struct Note {
    #[id]
    id: i64,
    #[tenant]
    owner: String,
    #[search]
    text: String,
}

#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "remarks")]
struct Remark {
    #[id(assigned)]
    id: i64,
    #[belongs_to(Note)]
    note: i64,
    #[tenant]
    owner: String,
}

/// The same table without the column, for a schema or a database of its own.
#[derive(Debug, Clone, PartialEq, Entity)]
#[entity(table = "pages")]
struct Leaf {
    #[id]
    id: i64,
    text: String,
}

fn note(text: &str) -> Note {
    Note {
        id: 0,
        // What the caller says about it does not count.
        owner: "someone".to_owned(),
        text: text.to_owned(),
    }
}

fn tenant(name: &str) -> Tenant {
    Tenant::new(name).unwrap()
}

macro_rules! rows {
    ($database:ident, $driver:ty, $id:literal) => {
        use super::*;

        #[repository($database)]
        trait Notes: Crud<Note, i64> + ChildrenOf<Note, Remark> {
            #[query("select * from notes where owner = :tenant and text = :text")]
            async fn called(&self, text: &str) -> Result<Vec<Note>, DataError>;
        }

        #[repository($database)]
        trait Remarks: Crud<Remark, i64> {}

        async fn check(database: scafra::Db<$driver>) {
            let text = concat!(
                "create table notes (id ",
                $id,
                ", owner varchar(63) not null, text varchar(100) not null)"
            );
            let remarks = "create table remarks (id bigint primary key, note bigint not null, \
                           owner varchar(63) not null)";
            Migrations::new(&[(1, "notes", text), (2, "remarks", remarks)])
                .run(database.pool())
                .await
                .unwrap();
            let notes = NotesSqlx::new(database.clone());
            let remarks: &dyn Remarks = &RemarksSqlx::new(database);
            let (north, south) = (tenant("north"), tenant("south"));

            let (first, second) = north
                .clone()
                .scope(async {
                    let first = notes.insert(note("a")).await.unwrap();
                    let second = notes.insert(note("b")).await.unwrap();
                    assert_eq!(first.owner, "north");
                    let remark = Remark {
                        id: 1,
                        note: first.id,
                        owner: String::new(),
                    };
                    assert_eq!(remarks.insert(remark).await.unwrap().owner, "north");
                    (first, second)
                })
                .await;

            south
                .scope(async {
                    let own = notes.insert(note("a")).await.unwrap();
                    assert_eq!(notes.count().await.unwrap(), 1);
                    assert_eq!(
                        notes.list(Page::default()).await.unwrap().items,
                        std::slice::from_ref(&own)
                    );
                    assert_eq!(notes.list(Page::new(1, 1)).await.unwrap().items, []);
                    assert_eq!(notes.called("a").await.unwrap(), std::slice::from_ref(&own));
                    assert_eq!(notes.find(&first.id).await.unwrap(), None);
                    let ids = [first.id, second.id, own.id];
                    assert_eq!(
                        notes.find_many(&ids).await.unwrap(),
                        std::slice::from_ref(&own)
                    );
                    for search in [
                        Search::new().sorted("-text").unwrap(),
                        Search::new().filter("text", Operator::Equal, "a").unwrap(),
                        Search::new()
                            .filter("text", Operator::Contains, "a")
                            .unwrap(),
                    ] {
                        let found = notes.search(&search).await.unwrap().items;
                        assert_eq!(found, std::slice::from_ref(&own));
                    }
                    assert!(notes
                        .children_of(std::slice::from_ref(&first))
                        .await
                        .unwrap()
                        .is_empty());
                    let stolen = Note {
                        text: "x".to_owned(),
                        ..first.clone()
                    };
                    let error = notes.update(&stolen).await.unwrap_err();
                    assert!(matches!(error, DataError::NotFound));
                    assert!(!notes.delete(&first.id).await.unwrap());
                    let mine = Note {
                        text: "c".to_owned(),
                        ..own
                    };
                    let mine = notes.update(&mine).await.unwrap();
                    assert_eq!((mine.owner.as_str(), mine.text.as_str()), ("south", "c"));
                })
                .await;

            north
                .scope(async {
                    assert_eq!(notes.get(&first.id).await.unwrap(), first);
                    let children = notes
                        .children_of(std::slice::from_ref(&first))
                        .await
                        .unwrap();
                    assert_eq!(children.of(&first.id).len(), 1);
                    assert!(notes.delete(&second.id).await.unwrap());
                })
                .await;

            // Work without a customer sees nothing at all.
            for result in [
                notes.count().await.map(drop),
                notes.list(Page::default()).await.map(drop),
                notes.find(&first.id).await.map(drop),
                notes.find_many(&[first.id]).await.map(drop),
                notes
                    .search(&Search::new().sorted("text").unwrap())
                    .await
                    .map(drop),
                notes.insert(note("x")).await.map(drop),
                notes.update(&first).await.map(drop),
                notes.delete(&first.id).await.map(drop),
                notes.called("a").await.map(drop),
                notes
                    .children_of(std::slice::from_ref(&first))
                    .await
                    .map(drop),
            ] {
                assert!(matches!(result, Err(DataError::NoTenant)), "{result:?}");
            }
        }
    };
}

macro_rules! places {
    ($database:ident, $driver:ty, $id:literal) => {
        #[repository($database)]
        trait Leaves: Crud<Leaf, i64> {
            #[query("select text from pages order by id")]
            async fn texts(&self) -> Result<Vec<String>, DataError>;
        }

        fn leaf(text: &str) -> Leaf {
            Leaf {
                id: 0,
                text: text.to_owned(),
            }
        }

        /// For schemas and databases: the statements are the same for everyone.
        async fn check_places(database: scafra::Db<$driver>) {
            let pages = concat!(
                "create table pages (id ",
                $id,
                ", text varchar(100) not null)"
            );
            let migrations = Migrations::new(Box::leak(Box::new([(1, "pages", pages)])));
            let (north, south) = (tenant("north"), tenant("south-2"));
            for tenant in [&north, &south, &north] {
                database.prepare_tenant(tenant, &migrations).await.unwrap();
            }
            let leaves = LeavesSqlx::new(database.clone());
            // Many at once share the connections.
            let mut work = Vec::new();
            for number in 0..40 {
                let (tenant, leaves) = (
                    if number % 2 == 0 { &north } else { &south },
                    leaves.clone(),
                );
                let name = tenant.name().to_owned();
                work.push(tokio::spawn(tenant.clone().scope(async move {
                    leaves.insert(leaf(&name)).await.unwrap();
                    let seen = leaves.texts().await.unwrap();
                    assert!(seen.iter().all(|text| *text == name), "{name} saw {seen:?}");
                    scafra::data::unit_of_work(async {
                        leaves.insert(leaf(&name)).await?;
                        let seen = leaves.texts().await?;
                        assert!(seen.iter().all(|text| *text == name), "{name} saw {seen:?}");
                        Ok::<_, DataError>(())
                    })
                    .await
                    .unwrap();
                })));
            }
            for work in work {
                work.await.unwrap();
            }
            for tenant in [&north, &south] {
                let count = tenant.clone().scope(leaves.count()).await.unwrap();
                assert_eq!(count, 40);
            }
            // There is no such table for nobody, or for a customer that is new.
            assert!(leaves.count().await.is_err());
            assert!(tenant("new").scope(leaves.count()).await.is_err());

            // A transaction cannot go from one customer to another one.
            let tx = north.clone().scope(database.begin()).await.unwrap();
            let error = tx.scope(south.scope(leaves.count())).await.unwrap_err();
            assert!(matches!(error, DataError::SeveralDatabases), "{error:?}");
            let own = tx.scope(north.clone().scope(leaves.count())).await;
            assert_eq!(own.unwrap(), 40);
        }
    };
}

fn options(schemas: bool) -> PoolOptions {
    PoolOptions {
        max_connections: 3,
        schemas,
        ..PoolOptions::default()
    }
}

/// A new database on the server.
async fn database_on<D: Driver>(url: &str, name: &str) -> String {
    let server = scafra::Db::<D>::connect(url, &PoolOptions::default())
        .await
        .unwrap();
    let name = format!("{name}_{}", std::process::id());
    let mut connection = server.acquire().await.unwrap();
    for sql in [
        format!("drop database if exists `{name}`"),
        format!("create database `{name}`"),
    ] {
        let sql = if D::NAME == "PostgreSQL" {
            sql.replace('`', "\"")
        } else {
            sql
        };
        D::batch(&mut connection, scafra::data::__private::trusted(sql))
            .await
            .unwrap();
    }
    let start = url.rfind('/').unwrap();
    format!("{}/{name}", &url[..start])
}

mod postgres {
    rows!(
        postgres,
        sqlx::Postgres,
        "bigint generated always as identity primary key"
    );
    places!(
        postgres,
        sqlx::Postgres,
        "bigint generated always as identity primary key"
    );

    fn server() -> String {
        std::env::var("SCAFRA_TEST_DATABASE_URL").expect("SCAFRA_TEST_DATABASE_URL")
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL"]
    async fn rows_belong_to_one_customer() {
        let url = database_on::<sqlx::Postgres>(&server(), "tenant_rows").await;
        check(scafra::Db::connect(&url, &options(false)).await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL"]
    async fn schemas_belong_to_one_customer() {
        let url = database_on::<sqlx::Postgres>(&server(), "tenant_schemas").await;
        let database = scafra::Db::connect(&url, &options(true)).await.unwrap();
        let database = database.with_tenant_schemas().unwrap();
        check_places(database.clone()).await;
        // The pool itself is as it was, also after the work above.
        for _ in 0..6 {
            let path = paths_of(&database).await;
            assert_eq!(path, "\"$user\", public");
        }
    }

    async fn paths_of(database: &scafra::Db<sqlx::Postgres>) -> String {
        sqlx::query_scalar("show search_path")
            .fetch_one(database.pool())
            .await
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL"]
    async fn databases_belong_to_one_customer() {
        let main = database_on::<sqlx::Postgres>(&server(), "tenant_main").await;
        for name in ["pg_north", "pg_south-2"] {
            database_on::<sqlx::Postgres>(&server(), name).await;
        }
        let start = main.rfind('/').unwrap();
        let address = format!("{}/pg_{{tenant}}_{}", &main[..start], std::process::id());
        let database = scafra::Db::connect(&main, &options(false)).await.unwrap();
        check_places(
            database
                .with_tenant_databases(&address, options(false))
                .unwrap(),
        )
        .await;
    }
}

mod mysql {
    rows!(mysql, sqlx::MySql, "bigint auto_increment primary key");
    places!(mysql, sqlx::MySql, "bigint auto_increment primary key");

    fn server() -> String {
        std::env::var("SCAFRA_TEST_MYSQL_URL").expect("SCAFRA_TEST_MYSQL_URL")
    }

    #[tokio::test]
    #[ignore = "needs MySQL"]
    async fn rows_belong_to_one_customer() {
        let url = database_on::<sqlx::MySql>(&server(), "tenant_rows").await;
        check(scafra::Db::connect(&url, &options(false)).await.unwrap()).await;
    }

    #[tokio::test]
    #[ignore = "needs MySQL"]
    async fn databases_belong_to_one_customer() {
        let main = database_on::<sqlx::MySql>(&server(), "tenant_main").await;
        for name in ["my_north", "my_south-2"] {
            database_on::<sqlx::MySql>(&server(), name).await;
        }
        let start = main.rfind('/').unwrap();
        let address = format!("{}/my_{{tenant}}_{}", &main[..start], std::process::id());
        let database = scafra::Db::connect(&main, &options(false)).await.unwrap();
        assert!(database.clone().with_tenant_schemas().is_err());
        check_places(
            database
                .with_tenant_databases(&address, options(false))
                .unwrap(),
        )
        .await;
    }
}

mod sqlite {
    rows!(sqlite, sqlx::Sqlite, "integer primary key");
    places!(sqlite, sqlx::Sqlite, "integer primary key");

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("scafra-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[tokio::test]
    async fn rows_belong_to_one_customer() {
        let folder = folder("tenant-rows");
        let url = format!("sqlite://{}/rows.db?mode=rwc", folder.display());
        check(scafra::Db::connect(&url, &options(false)).await.unwrap()).await;
        // Windows does not remove a file that a connection still has open.
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn databases_belong_to_one_customer() {
        let folder = folder("tenant-databases");
        let address = format!("sqlite://{}/{{tenant}}.db?mode=rwc", folder.display());
        let main = address.replace("{tenant}", "main");
        let database = scafra::Db::connect(&main, &options(false)).await.unwrap();
        check_places(
            database
                .with_tenant_databases(&address, options(false))
                .unwrap(),
        )
        .await;
        // Windows does not remove a file that a connection still has open.
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Two files show where a query went.
    #[tokio::test]
    async fn only_transactions_that_read_go_to_the_replica() {
        let folder = folder("replica");
        let open = |name: &str| {
            let url = format!("sqlite://{}/{name}.db?mode=rwc", folder.display());
            async move {
                scafra::Db::<sqlx::Sqlite>::connect(&url, &options(false))
                    .await
                    .unwrap()
            }
        };
        let (main, copy) = (open("main").await, open("copy").await);
        for (database, text) in [(&main, "main"), (&copy, "copy")] {
            let create = "create table pages (id integer primary key, text varchar(100) not null)";
            database.statement(create).execute().await.unwrap();
            LeavesSqlx::new(database.clone())
                .insert(leaf(text))
                .await
                .unwrap();
        }
        let leaves = LeavesSqlx::new(main.clone().with_replica(copy.pool().clone()));
        let read = |options| scafra::data::unit_of_work_with(options, leaves.texts());
        assert_eq!(leaves.texts().await.unwrap(), ["main"]);
        assert_eq!(read(TransactionOptions::new()).await.unwrap(), ["main"]);
        assert_eq!(
            read(TransactionOptions::new().read_only()).await.unwrap(),
            ["copy"]
        );
        // Without the replica the main database answers.
        copy.pool().close().await;
        assert_eq!(
            read(TransactionOptions::new().read_only()).await.unwrap(),
            ["main"]
        );
        // Windows does not remove a file that a connection still has open.
        let _ = std::fs::remove_dir_all(folder);
    }
}
