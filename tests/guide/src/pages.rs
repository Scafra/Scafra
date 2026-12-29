use askama::Template;
use scafra::{
    prelude::*,
    web::axum::response::{IntoResponse, Redirect},
};
use scafra_mail::{Mail, Mailer};
use scafra_session::Session;
use scafra_views::{Submitted, View};
use serde::Deserialize;

#[derive(Deserialize, Validate)]
pub struct NewOrder {
    #[validate(email)]
    email: String,
    #[serde(default)]
    #[validate(length(max = 500))]
    note: String,
}

#[derive(Template)]
#[template(path = "welcome.html")]
struct WelcomeMail<'a> {
    name: &'a str,
    link: &'a str,
}

#[service]
pub struct Desk {
    mailer: Mailer,
}

impl Desk {
    async fn add(&self, order: NewOrder) -> Result<()> {
        self.welcome("Ada", &order.email, "https://shop.example.com")
            .await
    }

    async fn welcome(&self, name: &str, email: &str, link: &str) -> Result<()> {
        // [mail]
        let page = WelcomeMail { name, link };
        self.mailer
            .send(Mail::to(email).subject("Welcome").html(page))
            .await?;
        // [/mail]
        Ok(())
    }
}

// [form]
#[derive(Template)]
#[template(path = "new_order.html")]
struct NewOrderPage {
    form: Submitted<NewOrder>,
}

#[post("/desk")]
async fn create(desk: Arc<Desk>, form: Submitted<NewOrder>) -> Result<Response> {
    let order = match form.accept() {
        Ok(order) => order,
        // The same page, with what was written and an explanation at each field.
        Err(form) => return Ok(View(NewOrderPage { form }).invalid()),
    };
    desk.add(order).await?;
    Ok(Redirect::to("/desk").into_response())
}
// [/form]

#[derive(Deserialize, Validate)]
pub struct Login {
    name: String,
}

pub struct User {
    id: i64,
    roles: Vec<String>,
}

#[service]
pub struct Users;

impl Users {
    async fn check(&self, form: Submitted<Login>) -> Result<User> {
        let login = form.accept().map_err(|_| AppError::NotFound)?;
        let roles = vec![login.name];
        Ok(User { id: 7, roles })
    }
}

// [login]
#[post("/login")]
#[public]
#[limits(rate = "10/1m")]
async fn login(session: Session, users: Arc<Users>, form: Submitted<Login>) -> Result<Response> {
    let user = users.check(form).await?;
    session.login(CurrentUser::new(user.id.to_string()).with_roles(user.roles))?;
    Ok(Redirect::to("/").into_response())
}
// [/login]
