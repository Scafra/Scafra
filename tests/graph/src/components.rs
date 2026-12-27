use std::{
    collections::HashMap,
    marker::PhantomData,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
};

use scafra::{prelude::*, web::axum::http::HeaderMap};

#[derive(Clone, Debug, PartialEq)]
pub struct User(pub String);
#[derive(Clone, Debug, PartialEq)]
pub struct Order(pub u32);

pub trait Store<T>: Send + Sync {
    fn put(&self, key: u32, value: T) -> usize;
}

/// One component for each type it is injected with.
#[service]
pub struct Cache<T> {
    clock: Arc<Clock>,
    #[state]
    values: Mutex<HashMap<u32, T>>,
    marker: PhantomData<fn() -> T>,
}

impl<T: Send> Store<T> for Cache<T> {
    fn put(&self, key: u32, value: T) -> usize {
        self.clock.tick();
        let mut values = self.values.lock().unwrap();
        values.insert(key, value);
        values.len()
    }
}

#[service]
pub struct Clock {
    #[state]
    ticks: AtomicU32,
}

impl Clock {
    pub fn tick(&self) -> u32 {
        self.ticks.fetch_add(1, Ordering::Relaxed) + 1
    }
}

pub struct Limit<T>(pub usize, PhantomData<fn() -> T>);

#[provides]
pub fn limit<T>() -> Limit<T> {
    Limit(std::mem::size_of::<T>(), PhantomData)
}

#[service]
pub struct Shop {
    users: Arc<dyn Store<User>>,
    orders: Arc<Cache<Order>>,
    limit: Arc<Limit<u64>>,
}

impl Shop {
    pub fn sizes(&self) -> (usize, usize, usize) {
        self.users.put(1, User("ada".into()));
        self.users.put(2, User("bob".into()));
        (
            self.users.put(2, User("eve".into())),
            self.orders.put(1, Order(7)),
            self.limit.0,
        )
    }
}

pub trait Mailer: Send + Sync {
    fn kind(&self) -> &'static str;
}

#[service(when = "mail.kind = smtp")]
pub struct Smtp;
impl Mailer for Smtp {
    fn kind(&self) -> &'static str {
        "smtp"
    }
}

#[service(when = "mail.kind = console")]
pub struct Console;
impl Mailer for Console {
    fn kind(&self) -> &'static str {
        "console"
    }
}

/// Used when the configuration selects no other.
#[service(default)]
pub struct Discard;
impl Mailer for Discard {
    fn kind(&self) -> &'static str {
        "discard"
    }
}

#[service(when = "reports.enabled")]
pub struct Reports;

#[service]
pub struct Outbox {
    pub mailer: Arc<dyn Mailer>,
    pub reports: Option<Arc<Reports>>,
}

static NUMBERS: AtomicU32 = AtomicU32::new(0);

/// A new one for each place it is injected.
#[provides(scope = transient)]
pub fn connection(clock: Arc<Clock>) -> Connection {
    clock.tick();
    Connection(NUMBERS.fetch_add(1, Ordering::Relaxed))
}
pub struct Connection(pub u32);

#[service]
pub struct Pair {
    first: Connection,
    second: Connection,
}

impl Pair {
    pub fn differ(&self) -> bool {
        self.first.0 != self.second.0
    }
}

/// Nothing uses it, so it is not part of the program.
#[service]
#[allow(dead_code, reason = "the graph leaves it out")]
pub struct Forgotten;

pub static CREATED: AtomicU32 = AtomicU32::new(0);

pub struct Renderer(pub u32);

#[provides]
pub async fn renderer(_clock: Arc<Clock>) -> Renderer {
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    Renderer(CREATED.fetch_add(1, Ordering::SeqCst) + 1)
}

impl AsyncResource for Renderer {
    type ShutdownError = std::convert::Infallible;
    async fn shutdown(
        &self,
        _reason: ShutdownReason,
        _policy: ShutdownPolicy,
    ) -> std::result::Result<(), Self::ShutdownError> {
        Ok(())
    }
}

#[service]
pub struct Documents {
    pub renderer: Lazy<Renderer>,
}

/// Who asks. Created once in each request.
pub struct Tenant {
    pub name: String,
    pub number: u32,
}

#[provides(scope = request)]
pub async fn tenant(headers: HeaderMap, clock: Arc<Clock>) -> Result<Tenant> {
    let name = headers
        .get("x-tenant")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| AppError::public_validation("the header x-tenant is missing"))?;
    Ok(Tenant {
        name: name.to_owned(),
        number: clock.tick(),
    })
}

#[service(scope = request)]
pub struct Greeting {
    tenant: Scoped<Tenant>,
    clock: Arc<Clock>,
}

impl Greeting {
    pub fn text(&self) -> String {
        let _ = &self.clock;
        format!("{} {}", self.tenant.name, self.tenant.number)
    }
}
