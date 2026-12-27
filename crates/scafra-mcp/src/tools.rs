//! The functions with `#[tool]`.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
};

use scafra::{
    core::BoxError,
    foundation::{FieldError, ProblemDetails},
    web::{
        axum::{
            body::to_bytes,
            http::{header, response::Parts},
            response::{IntoResponse, Response},
        },
        openapi::schemars::{generate::SchemaSettings, JsonSchema},
    },
    CurrentUser, FieldErrors,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

/// The largest answer that an agent gets. More text than this helps no model.
const MAX_ANSWER: usize = 1024 * 1024;

type Answer = Pin<Box<dyn Future<Output = Response> + Send>>;
type Work = Box<dyn Fn(Value) -> Result<Answer, String> + Send + Sync>;

/// What a tool does to the application, in the words of the protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hints {
    /// It changes nothing.
    pub read_only: bool,
    /// It removes or overwrites something.
    pub destructive: bool,
    /// A second call with the same input does nothing more.
    pub idempotent: bool,
}

/// Used by generated code.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Function {
    pub name: &'static str,
    pub text: &'static str,
    pub hints: Hints,
    pub roles: &'static [&'static str],
    pub scopes: &'static [&'static str],
}

struct Tool {
    function: Function,
    input: Value,
    output: Option<Value>,
    work: Work,
}

/// Every function with `#[tool]`. Take it in a component to list or call them.
#[derive(Clone, Default)]
pub struct Tools(
    Arc<Mutex<BTreeMap<&'static str, Arc<Tool>>>>,
    Arc<Mutex<Vec<String>>>,
);

impl std::fmt::Debug for Tools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("Tools").field(&self.names()).finish()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tools {
    /// Adds a function with `#[tool]`.
    #[doc(hidden)]
    pub fn register<T, F, Fut, R>(
        &self,
        function: Function,
        output: Option<Value>,
        check: fn(&T) -> Result<(), FieldErrors>,
        work: F,
    ) where
        T: DeserializeOwned + JsonSchema + Send + Sync + 'static,
        F: Fn(Arc<T>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = R> + Send + 'static,
        R: IntoResponse,
    {
        let work: Work = Box::new(move |input| {
            let input: T = serde_json::from_value(input).map_err(|error| error.to_string())?;
            check(&input).map_err(|errors| list(&errors.0).collect::<Vec<_>>().join("\n"))?;
            let answer = work(Arc::new(input));
            Ok(Box::pin(async move { answer.await.into_response() }))
        });
        let tool = Tool {
            function,
            input: schema::<T>(),
            output: output.filter(|schema| schema["type"] == "object"),
            work,
        };
        if lock(&self.0)
            .insert(function.name, Arc::new(tool))
            .is_some()
        {
            lock(&self.1).push(format!(
                "two functions with `#[tool]` are named `{0}`; give one of them another name with `name = \"...\"`",
                function.name
            ));
        }
    }

    pub(crate) fn check(&self) -> Result<(), BoxError> {
        let problems = lock(&self.1);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; ").into())
        }
    }

    /// The names of all tools, also those that a caller may not use.
    pub fn names(&self) -> Vec<&'static str> {
        lock(&self.0).keys().copied().collect()
    }

    /// What the user may call, as the protocol describes it.
    pub fn list(&self, user: Option<&CurrentUser>) -> Vec<Value> {
        let tools = lock(&self.0);
        tools
            .values()
            .filter(|tool| tool.allows(user))
            .map(|tool| tool.describe())
            .collect()
    }

    /// Calls a tool as the user of this request. `None` when there is none with
    /// this name that the user may call.
    pub async fn call(&self, name: &str, input: Value) -> Option<Value> {
        let tool = lock(&self.0).get(name).cloned()?;
        if !tool.allows(CurrentUser::current().as_ref()) {
            tracing::warn!(tool = tool.function.name, "a caller may not use this tool");
            return None;
        }
        Some(match (tool.work)(input) {
            Ok(answer) => result(answer.await).await,
            Err(mistake) => text(&mistake, true),
        })
    }
}

impl Tool {
    fn allows(&self, user: Option<&CurrentUser>) -> bool {
        let Function { roles, scopes, .. } = self.function;
        let role =
            |user: &CurrentUser| roles.is_empty() || roles.iter().any(|role| user.has_role(role));
        let scope = |user: &CurrentUser| scopes.iter().all(|scope| user.has_scope(scope));
        (roles.is_empty() && scopes.is_empty())
            || user.is_some_and(|user| role(user) && scope(user))
    }

    fn describe(&self) -> Value {
        let hints = self.function.hints;
        let mut tool = json!({
            "name": self.function.name,
            "description": self.function.text,
            "inputSchema": self.input,
            "annotations": {
                "readOnlyHint": hints.read_only,
                "destructiveHint": hints.destructive,
                "idempotentHint": hints.idempotent || hints.read_only,
                "openWorldHint": false,
            },
        });
        if let Some(output) = &self.output {
            tool["outputSchema"] = output.clone();
        }
        tool
    }
}

/// The schema of a type with everything that it needs.
fn schema<T: JsonSchema>() -> Value {
    let mut settings = SchemaSettings::draft2020_12();
    settings.meta_schema = None;
    let mut schema = settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value();
    if let Some(schema) = schema.as_object_mut() {
        // The name of a type in Rust says nothing to an agent.
        schema.remove("title");
        schema.entry("type").or_insert_with(|| json!("object"));
    }
    schema
}

fn text(text: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// What a route would answer, for an agent.
async fn result(response: Response) -> Value {
    let (head, body) = response.into_parts();
    let Ok(body) = to_bytes(body, MAX_ANSWER).await else {
        return text("the answer is too long; ask for less", true);
    };
    let kind = head
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .unwrap_or_default();
    if head.status.is_client_error() || head.status.is_server_error() {
        return text(&mistake(&head), true);
    }
    let Ok(answer) = std::str::from_utf8(&body) else {
        return text("the answer is not text", true);
    };
    let mut result = text(if answer.is_empty() { "done" } else { answer }, false);
    if kind.starts_with("application/json") {
        // Only an object fits all versions of the protocol.
        if let Ok(Value::Object(value)) = serde_json::from_str(answer) {
            result["structuredContent"] = Value::Object(value);
        }
    }
    result
}

/// The same that a client of a route sees: reasons that it must not know are in
/// the log only.
fn mistake(head: &Parts) -> String {
    let title = head.status.canonical_reason().unwrap_or("the tool failed");
    let problem = head.extensions.get::<ProblemDetails>();
    let detail = problem.and_then(|problem| problem.detail.as_deref());
    let mut lines = vec![detail.unwrap_or(title).to_owned()];
    if let Some(problem) = problem {
        lines.extend(list(&problem.errors));
        lines.push(format!("code: {}", problem.code));
    }
    lines.join("\n")
}

fn list(errors: &[FieldError]) -> impl Iterator<Item = String> + '_ {
    errors
        .iter()
        .map(|error| format!("{}: {}", error.field, error.message))
}

/// Finds out what a type can do without asking for it. Rust prefers a method
/// that needs fewer references.
#[doc(hidden)]
pub mod probe {
    use std::marker::PhantomData;

    use scafra::{web::openapi::schemars::JsonSchema, FieldErrors, Json, Validate};
    use serde_json::Value;

    pub struct Probe<T>(PhantomData<fn() -> T>);

    impl<T> Probe<T> {
        #[allow(clippy::new_without_default)]
        pub const fn new() -> Self {
            Self(PhantomData)
        }
    }

    pub trait Checked<T> {
        fn check(&self) -> fn(&T) -> Result<(), FieldErrors>;
    }
    impl<T: Validate> Checked<T> for Probe<T> {
        fn check(&self) -> fn(&T) -> Result<(), FieldErrors> {
            T::validate
        }
    }
    pub trait Unchecked<T> {
        fn check(&self) -> fn(&T) -> Result<(), FieldErrors>;
    }
    impl<T> Unchecked<T> for &Probe<T> {
        fn check(&self) -> fn(&T) -> Result<(), FieldErrors> {
            |_| Ok(())
        }
    }

    pub trait Known {
        fn output(&self) -> Option<Value>;
    }
    impl<T: JsonSchema> Known for Probe<Json<T>> {
        fn output(&self) -> Option<Value> {
            Some(super::schema::<T>())
        }
    }
    impl<T: JsonSchema, E> Known for Probe<Result<Json<T>, E>> {
        fn output(&self) -> Option<Value> {
            Some(super::schema::<T>())
        }
    }
    pub trait Unknown {
        fn output(&self) -> Option<Value> {
            None
        }
    }
    impl<T> Unknown for &Probe<T> {}
}
