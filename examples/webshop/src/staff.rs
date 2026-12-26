//! The pages for the people who run the shop.

use askama::Template;
use scafra::{prelude::*, web::axum::response::Redirect};
use scafra_session::{is_own_page, Session};
use scafra_views::{Submitted, View};
use serde::Deserialize;

use crate::{
    catalog::{Category, Product, Products},
    orders::{Order, OrderLine, OrderLines, OrderShipped, Orders, Status},
    pages::Message,
    settings::{read_kroner, ShopSettings},
};

const ROLE: &str = "staff";

#[derive(Entity)]
#[entity(table = "staff")]
pub struct Member {
    #[id]
    pub id: i64,
    pub email: String,
    pub password: String,
}

#[repository]
pub trait Staff: Crud<Member, i64> {
    #[query("select * from staff where email = :email")]
    async fn by_email(&self, email: &str) -> Result<Option<Member>, DataError>;

    #[query("update staff set password = :password where id = :id")]
    async fn set_password(&self, id: i64, password: &str) -> Result<u64, DataError>;
}

fn tidy(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Somebody has to be the first.
#[on_start]
async fn hire_the_first(
    staff: Arc<dyn Staff>,
    passwords: Passwords,
    settings: Settings<ShopSettings>,
) -> Result<()> {
    let (Some(email), Some(password)) =
        (&settings.first_staff_email, &settings.first_staff_password)
    else {
        return Ok(());
    };
    if staff.count().await? > 0 {
        return Ok(());
    }
    if let Some(problem) = passwords.problem(password.expose()) {
        error!(%problem, "`shop.first_staff_password` cannot be used");
        return Err(problem.into());
    }
    let member = Member {
        id: 0,
        email: tidy(email),
        password: passwords.hash(password.expose()).await?,
    };
    match staff.insert(member).await {
        // Another instance was faster.
        Ok(_) | Err(DataError::Conflict { .. }) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

// Login

#[derive(Deserialize, Validate)]
pub struct Login {
    email: String,
    password: String,
    /// The page that the person wanted to see.
    next: Option<String>,
}

#[derive(Template)]
#[template(path = "staff/login.html")]
struct LoginPage {
    form: Submitted<Login>,
}

#[derive(Deserialize)]
struct Next {
    next: Option<String>,
}

#[get("/staff/login")]
#[public]
async fn login_page(Query(Next { next }): Query<Next>) -> View<LoginPage> {
    let form = Submitted::with(next.map(|next| ("next", next)));
    View(LoginPage { form })
}

#[post("/staff/login")]
#[public]
#[limits(rate = "10/1m")]
async fn login(
    staff: Arc<dyn Staff>,
    passwords: Passwords,
    session: Session,
    audit: Audit,
    form: Submitted<Login>,
) -> Result<Response> {
    let (email, password) = form.value().map_or((String::new(), ""), |login| {
        (tidy(&login.email), login.password.as_str())
    });
    let member = staff.by_email(&email).await?;
    // It takes as long when there is no such person.
    let hash = member.as_ref().map(|member| member.password.as_str());
    let checked = passwords.check(password, hash).await?;
    let Some(member) = member.filter(|_| checked.is_right()) else {
        audit
            .record(AuditEvent::new("login_failed").user_name(&email))
            .await;
        let form = form.reject("", "The mail address or the password is wrong.");
        return Ok(View(LoginPage { form }).invalid());
    };
    if let PasswordCheck::Upgrade(hash) = checked {
        staff.set_password(member.id, &hash).await?;
    }
    session.login(CurrentUser::new(member.email).with_roles([ROLE]))?;
    let next = form.accept().ok().and_then(|login| login.next);
    let next = next.filter(|next| is_own_page(next));
    Ok(Redirect::to(next.as_deref().unwrap_or("/staff")).into_response())
}

#[post("/staff/logout")]
#[public]
async fn logout(session: Session) -> Redirect {
    session.logout();
    Redirect::to("/staff/login")
}

// Orders

#[derive(Template)]
#[template(path = "staff/orders.html")]
struct OrdersPage {
    message: Message,
    orders: Vec<Order>,
}

#[get("/staff")]
#[roles("staff")]
async fn orders(orders: Arc<dyn Orders>, message: Message) -> Result<View<OrdersPage>> {
    let orders = orders.latest().await?;
    Ok(View(OrdersPage { message, orders }))
}

#[derive(Template)]
#[template(path = "staff/order.html")]
struct OrderPage {
    message: Message,
    order: Order,
    lines: Vec<OrderLine>,
}

#[get("/staff/orders/{id}")]
#[roles("staff")]
async fn order(
    orders: Arc<dyn Orders>,
    lines: Arc<dyn OrderLines>,
    message: Message,
    Path(id): Path<i64>,
) -> Result<View<OrderPage>> {
    let order = orders.get(&id).await?;
    let lines = lines.of(id).await?;
    Ok(View(OrderPage {
        message,
        order,
        lines,
    }))
}

#[service]
pub struct Shipping {
    orders: Arc<dyn Orders>,
    events: Events,
}

impl Shipping {
    /// `false` when the order is not paid, or was sent before.
    #[transactional]
    pub async fn ship(&self, id: i64) -> Result<bool, DataError> {
        let sent = self
            .orders
            .change(id, Status::Paid, Status::Shipped)
            .await?
            == 1;
        if sent {
            let order = self.orders.get(&id).await?;
            self.events.publish(OrderShipped { order }).await?;
        }
        Ok(sent)
    }
}

#[post("/staff/orders/{id}/ship")]
#[roles("staff")]
async fn ship(shipping: Arc<Shipping>, session: Session, Path(id): Path<i64>) -> Result<Redirect> {
    let text = if shipping.ship(id).await? {
        "The order is marked as sent, and the customer gets a mail."
    } else {
        "Only an order that is paid can be sent."
    };
    Message::tell(&session, text)?;
    Ok(Redirect::to(&format!("/staff/orders/{id}")))
}

// Products

#[derive(Template)]
#[template(path = "staff/products.html")]
struct ProductsPage {
    message: Message,
    products: Vec<Product>,
}

#[get("/staff/products")]
#[roles("staff")]
async fn products(products: Arc<dyn Products>, message: Message) -> Result<View<ProductsPage>> {
    let products = products.everything().await?;
    Ok(View(ProductsPage { message, products }))
}

#[derive(Deserialize, Validate)]
pub struct EditedProduct {
    #[validate(length(min = 1, max = 100))]
    name: String,
    #[validate(length(min = 1, max = 2000))]
    description: String,
    category: Category,
    /// In kroner, as people write it.
    #[validate(custom = is_price)]
    price: String,
    #[validate(range(min = 0, max = 100_000))]
    stock: i64,
    visible: bool,
    version: i64,
}

fn is_price(text: &str) -> Result<(), &'static str> {
    match read_kroner(text) {
        Some(1..) => Ok(()),
        _ => Err("must be a price, such as 189.50"),
    }
}

impl EditedProduct {
    fn price_cents(&self) -> i64 {
        read_kroner(&self.price).unwrap_or_default()
    }
}

#[derive(Template)]
#[template(path = "staff/product.html")]
struct ProductPage {
    title: String,
    form: Submitted<EditedProduct>,
}

#[get("/staff/products/new")]
#[roles("staff")]
async fn new_product() -> View<ProductPage> {
    View(ProductPage {
        title: "New product".to_owned(),
        form: Submitted::with([("version", "0"), ("visible", "on")]),
    })
}

#[get("/staff/products/{id}")]
#[roles("staff")]
async fn edit_product(
    products: Arc<dyn Products>,
    Path(id): Path<i64>,
) -> Result<View<ProductPage>> {
    let product = products.get(&id).await?;
    let price = format!(
        "{}.{:02}",
        product.price_cents / 100,
        product.price_cents % 100
    );
    let mut fields = vec![
        ("name", product.name.clone()),
        ("description", product.description),
        ("category", product.category.key().to_owned()),
        ("price", price),
        ("stock", product.stock.to_string()),
        ("version", product.version.to_string()),
    ];
    if product.visible {
        fields.push(("visible", "on".to_owned()));
    }
    Ok(View(ProductPage {
        title: product.name,
        form: Submitted::with(fields),
    }))
}

#[post("/staff/products/new")]
#[roles("staff")]
async fn add_product(
    products: Arc<dyn Products>,
    session: Session,
    form: Submitted<EditedProduct>,
) -> Result<Response> {
    let new = match form.accept() {
        Ok(new) => new,
        Err(form) => {
            let title = "New product".to_owned();
            return Ok(View(ProductPage { title, form }).invalid());
        }
    };
    let product = Product {
        id: 0,
        price_cents: new.price_cents(),
        name: new.name,
        description: new.description,
        category: new.category,
        stock: new.stock,
        picture: "none.svg".to_owned(),
        visible: new.visible,
        version: 1,
    };
    let product = products.insert(product).await?;
    Message::tell(&session, &format!("{} was added.", product.name))?;
    Ok(Redirect::to("/staff/products").into_response())
}

#[post("/staff/products/{id}")]
#[roles("staff")]
async fn save_product(
    products: Arc<dyn Products>,
    session: Session,
    Path(id): Path<i64>,
    form: Submitted<EditedProduct>,
) -> Result<Response> {
    let known = products.get(&id).await?;
    let title = known.name.clone();
    let edited = match form.accept() {
        Ok(edited) => edited,
        Err(form) => return Ok(View(ProductPage { title, form }).invalid()),
    };
    let product = Product {
        price_cents: edited.price_cents(),
        name: edited.name,
        description: edited.description,
        category: edited.category,
        stock: edited.stock,
        visible: edited.visible,
        version: edited.version,
        ..known
    };
    let text = match products.update(&product).await {
        Ok(product) => format!("{} was saved.", product.name),
        Err(DataError::Stale) => {
            format!("{title} was sold or changed while you wrote, so nothing was saved. Try again.")
        }
        Err(error) => return Err(error.into()),
    };
    Message::tell(&session, &text)?;
    Ok(Redirect::to("/staff/products").into_response())
}
