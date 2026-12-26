//! Expenses of employees, with pages for the people in the office.

use scafra::prelude::*;
use scafra_admin::{Admin, AdminError, Resource};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema)]
#[entity(table = "people")]
#[serde(rename_all = "camelCase")]
pub struct Person {
    #[id]
    pub id: i64,
    #[search]
    pub name: String,
    pub password_hash: String,
    pub is_boss: bool,
}

#[repository]
pub trait People: Crud<Person, i64> {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum, Schema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A train, a plane or a taxi.
    Travel,
    Meal,
}

#[derive(Debug, Clone, Serialize, Deserialize, Entity, Schema, Validate)]
#[entity(table = "expenses")]
pub struct Expense {
    #[id]
    pub id: i64,
    #[belongs_to(Person)]
    pub person_id: i64,
    /// What the money was for.
    #[search]
    #[validate(length(min = 3, max = 80))]
    pub purpose: String,
    #[search]
    pub amount: i64,
    #[search]
    pub kind: Kind,
    pub paid: bool,
    pub note: Option<String>,
    #[column(json)]
    pub receipts: Vec<String>,
    #[version]
    pub version: i64,
    #[created_at]
    pub created_at: String,
}

#[repository]
pub trait Expenses: Crud<Expense, i64> {
    #[query("update expenses set paid = true where id = :id")]
    async fn pay(&self, id: i64) -> Result<u64, DataError>;
}

// [admin]
#[provides]
pub fn admin(people: Arc<dyn People>, expenses: Arc<dyn Expenses>) -> Admin {
    let payer = Arc::clone(&expenses);
    Admin::new()
        .with(Resource::new("people", people).without_delete())
        .with(
            Resource::new("expenses", expenses)
                .columns(["id", "person_id", "purpose", "amount", "kind"])
                .validated()
                .editable_by(["clerk"])
                .deletable_by(["owner"])
                .action("pay", "Pay out", move |expense: Expense| {
                    let expenses = Arc::clone(&payer);
                    async move {
                        if expense.paid {
                            return Err(AdminError::Refused("It is paid already.".to_owned()));
                        }
                        expenses.pay(expense.id).await?;
                        Ok(format!("{} is paid out.", expense.purpose))
                    }
                }),
        )
}
// [/admin]

#[derive(Debug, Serialize, Deserialize)]
pub struct PrintLetter {
    pub to: String,
}

#[job(retries = 0)]
async fn print_letter(letter: &PrintLetter) -> Result<(), String> {
    Err(format!("the printer has no paper for {}", letter.to))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boss(app: &TestApp) -> TestApp {
        app.as_user("ada").with_roles(["admin"])
    }

    async fn add_person(people: &Arc<dyn People>) -> i64 {
        let person = Person {
            id: 0,
            name: "Grace".to_owned(),
            password_hash: "very-secret-hash".to_owned(),
            is_boss: false,
        };
        people.insert(person).await.expect("a person").id
    }

    const TRAIN: [(&str, &str); 7] = [
        ("field.person_id", "1"),
        ("field.purpose", "Train to <Aarhus>"),
        ("field.amount", "399"),
        ("field.kind", "travel"),
        ("field.note", ""),
        ("field.receipts", "[\"a.pdf\"]"),
        ("field.version", "77"),
    ];

    #[scafra::test]
    async fn only_the_right_people_get_in(app: TestApp) {
        app.get("/admin").await.assert_status(401);
        app.as_user("eve").get("/admin").await.assert_status(403);
        app.as_user("eve")
            .get("/admin/people")
            .await
            .assert_status(403);
        app.as_user("eve")
            .get("/admin/-/queue")
            .await
            .assert_status(403);

        let clerk = app.as_user("bo").with_roles(["clerk"]);
        let page = clerk.get("/admin").await.assert_status(200).text();
        assert!(page.contains("/admin/expenses") && !page.contains("/admin/people"));
        assert!(!page.contains("/admin/-/queue"), "{page}");
        clerk.get("/admin/people").await.assert_status(403);

        let auditor = app.as_user("cy").with_roles(["auditor"]);
        auditor.get("/admin/people").await.assert_status(200);
        auditor.get("/admin/people/new").await.assert_status(403);
        auditor
            .post("/admin/people/new")
            .form(&[])
            .await
            .assert_status(403);
        let page = auditor
            .get("/admin/-/queue")
            .await
            .assert_status(200)
            .text();
        assert!(!page.contains("<button"), "{page}");
        let cancel = auditor.post("/admin/-/queue/cancel").form(&[("id", "1")]);
        cancel.await.assert_status(403);
    }

    #[scafra::test]
    async fn a_row_is_made_changed_and_deleted(app: TestApp, people: Arc<dyn People>) {
        add_person(&people).await;
        let boss = boss(&app);
        let form = boss
            .get("/admin/expenses/new")
            .await
            .assert_status(200)
            .text();
        assert!(form.contains("What the money was for."), "{form}");
        assert!(form.contains("maxlength=\"80\"") && form.contains("<option value=\"meal\""));
        assert!(!form.contains("field.version") && !form.contains("field.id"));

        let wrong = [
            ("field.purpose", "x"),
            ("field.amount", "many"),
            ("field.kind", "meal"),
        ];
        let page = boss
            .post("/admin/expenses/new")
            .form(&wrong)
            .await
            .assert_status(422)
            .text();
        assert!(page.contains("must be a whole number") && page.contains("value=\"many\""));

        let made = boss
            .post("/admin/expenses/new")
            .form(&TRAIN)
            .await
            .assert_status(303);
        assert_eq!(
            made.header("location"),
            Some("/admin/expenses/row/1?done=created")
        );
        let row = boss.get("/admin/expenses/row/1").await.assert_status(200);
        assert_eq!(row.header("cache-control"), Some("no-store"));
        let row = row.text();
        assert!(
            row.contains("Train to &#60;Aarhus&#62;") && !row.contains("<Aarhus>"),
            "{row}"
        );
        assert!(
            row.contains("<a href=\"/admin/people/row/1\">1</a>"),
            "{row}"
        );
        assert!(row.contains("<dt>Version</dt><dd>1</dd>"), "{row}");

        let seen = row
            .split("name=\"seen\" value=\"")
            .nth(1)
            .expect("what was seen");
        let seen = seen.split('"').next().unwrap_or_default().to_owned();
        let mut change = TRAIN.to_vec();
        change[2].1 = "450";
        change.push(("field.paid", "true"));
        change.push(("seen", &seen));
        boss.post("/admin/expenses/row/1")
            .form(&change)
            .await
            .assert_status(303);
        // The same form again: the row is another one now.
        let page = boss
            .post("/admin/expenses/row/1")
            .form(&change)
            .await
            .assert_status(409);
        assert!(page.text().contains("Somebody else has changed the row"));

        boss.get("/admin/expenses/row/1/delete")
            .await
            .assert_status(403);
        boss.post("/admin/expenses/row/1/delete")
            .form(&[])
            .await
            .assert_status(403);
        let owner = app.as_user("ada").with_roles(["owner"]);
        owner
            .get("/admin/expenses/row/1/delete")
            .await
            .assert_status(200);
        owner
            .post("/admin/expenses/row/1/delete")
            .form(&[])
            .await
            .assert_status(303);
        boss.get("/admin/expenses/row/1").await.assert_status(404);

        let log = boss.get("/admin/-/audit").await.assert_status(200).text();
        assert!(
            log.contains("admin_changed") && log.contains("amount, paid"),
            "{log}"
        );
        assert!(
            log.contains("admin_created") && log.contains("admin_deleted"),
            "{log}"
        );
        assert!(!log.contains("450"), "values are not in the log");
    }

    #[scafra::test]
    async fn the_rules_of_the_type_and_the_database_are_kept(
        app: TestApp,
        people: Arc<dyn People>,
    ) {
        add_person(&people).await;
        let boss = boss(&app);
        let post = |change: (&'static str, &'static str)| {
            let mut form = TRAIN.to_vec();
            for field in &mut form {
                if field.0 == change.0 {
                    *field = change;
                }
            }
            boss.post("/admin/expenses/new").form(&form)
        };
        let page = post(("field.purpose", "ab"))
            .await
            .assert_status(422)
            .text();
        assert!(page.contains("id=\"field.purpose-error\""), "{page}");
        post(("field.kind", "bribe")).await.assert_status(422);
        post(("field.receipts", "{")).await.assert_status(422);
        post(("field.person_id", "99")).await.assert_status(409);
        post(("field.amount", "2000000")).await.assert_status(422);
        let twice = [("field.name", "Grace")];
        // `password_hash` is hidden, so it is empty in a row that is made here.
        boss.post("/admin/people/new")
            .form(&twice)
            .await
            .assert_status(409);
    }

    #[scafra::test]
    async fn secrets_are_neither_shown_nor_lost(app: TestApp, people: Arc<dyn People>) {
        let id = add_person(&people).await;
        let boss = boss(&app);
        for page in ["/admin/people", "/admin/people/row/1", "/admin/people/new"] {
            let page = boss.get(page).await.assert_status(200).text();
            assert!(!page.contains("very-secret") && !page.to_lowercase().contains("password"));
        }
        let row = boss.get("/admin/people/row/1").await.text();
        let seen = row
            .split("name=\"seen\" value=\"")
            .nth(1)
            .expect("what was seen");
        let seen = seen.split('"').next().unwrap_or_default();
        let change = [
            ("field.name", "Hopper"),
            ("field.passwordHash", "mine"),
            ("seen", seen),
        ];
        boss.post("/admin/people/row/1")
            .form(&change)
            .await
            .assert_status(303);
        let person = people.get(&id).await.expect("the person");
        assert_eq!(person.name, "Hopper");
        assert_eq!(person.password_hash, "very-secret-hash");
        let guess = boss
            .get("/admin/people?passwordHash.contains=very")
            .await
            .assert_status(200);
        assert!(guess.text().contains("Hopper"), "the filter is not used");
    }

    #[scafra::test]
    async fn lists_are_searched_and_sorted(app: TestApp, people: Arc<dyn People>) {
        add_person(&people).await;
        let boss = boss(&app);
        for (purpose, amount) in [("Lunch", "90"), ("Taxi", "250"), ("Late lunch", "120")] {
            let mut form = TRAIN.to_vec();
            form[1].1 = purpose;
            form[2].1 = amount;
            boss.post("/admin/expenses/new")
                .form(&form)
                .await
                .assert_status(303);
        }
        let page = boss
            .get("/admin/expenses?purpose.contains=unch&sort=-amount&kind=")
            .await;
        let page = page.assert_status(200).text();
        let (late, lunch) = (page.find("Late lunch"), page.find(">Lunch<"));
        assert!(
            late.is_some() && late < lunch && !page.contains("Taxi"),
            "{page}"
        );
        assert!(page.contains("sort=amount"), "{page}");
        let page = boss
            .get("/admin/expenses?amount=many")
            .await
            .assert_status(200)
            .text();
        assert!(page.contains("has the wrong type"), "{page}");
    }

    #[scafra::test]
    async fn buttons_do_their_work_once(app: TestApp, people: Arc<dyn People>) {
        add_person(&people).await;
        let clerk = app.as_user("bo").with_roles(["clerk"]);
        clerk
            .post("/admin/expenses/new")
            .form(&TRAIN)
            .await
            .assert_status(303);
        let pay = || clerk.post("/admin/expenses/row/1/do/pay").form(&[]);
        assert!(pay()
            .await
            .assert_status(200)
            .text()
            .contains("is paid out."));
        assert!(pay()
            .await
            .assert_status(200)
            .text()
            .contains("It is paid already."));
        clerk
            .post("/admin/expenses/row/9/do/pay")
            .form(&[])
            .await
            .assert_status(404);
        clerk
            .post("/admin/expenses/row/1/do/steal")
            .form(&[])
            .await
            .assert_status(404);
        let foreign = clerk
            .post("/admin/expenses/row/1/do/pay")
            .form(&[])
            .header("origin", "https://evil.example");
        foreign.await.assert_status(403);
    }

    #[scafra::test]
    async fn a_job_that_failed_is_started_again(app: TestApp, queue: JobQueue) {
        let letter = PrintLetter {
            to: "Bo".to_owned(),
        };
        let id = queue.add(&letter).await.expect("the queue");
        app.settle().await;
        let boss = boss(&app);
        let page = boss.get("/admin/-/queue").await.assert_status(200).text();
        assert!(
            page.contains("the printer has no paper") && page.contains("failed"),
            "{page}"
        );
        let again = boss.post("/admin/-/queue/retry").form(&[("id", &id.0)]);
        assert!(again
            .await
            .assert_status(200)
            .text()
            .contains("Run now: done"));
        boss.post("/admin/-/queue/cancel")
            .form(&[("id", &id.0)])
            .await
            .assert_status(200);
        boss.get("/admin/-/loggers").await.assert_status(404);
    }
}
