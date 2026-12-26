//! The options of `#[service(...)]`, `#[provides(...)]` and the like.

use syn::{parse::Parser, spanned::Spanned, Error, Expr, ExprLit, Lit, Meta, Result, Token};

/// How long one value of a component lives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComponentScope {
    /// There is one value, for as long as the application runs.
    #[default]
    Singleton,
    /// Every place it is injected gets its own value.
    Transient,
    /// Created once in each request that asks for it.
    Request,
}

/// Selects a component by a configuration value when the application starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    /// The key in the configuration.
    pub key: String,
    /// `None` for `when = "mail.enabled"`, which needs the value `true`.
    pub expected: Option<String>,
    /// Whether the condition is turned around.
    pub negated: bool,
}

impl Condition {
    /// Reads `mail.enabled`, `!mail.enabled`, `mail.kind = smtp` or
    /// `mail.kind != smtp`.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let text = text.trim();
        let (key, expected, negated) = if let Some((key, value)) = text.split_once("!=") {
            (key, Some(value), true)
        } else if let Some((key, value)) = text.split_once('=') {
            (key, Some(value.trim_start_matches('=')), false)
        } else if let Some(key) = text.strip_prefix('!') {
            (key, None, true)
        } else {
            (text, None, false)
        };
        let key = key.trim();
        let valid = !key.is_empty()
            && key.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|character| character.is_alphanumeric() || "_-".contains(character))
            });
        let expected = expected.map(|value| value.trim().to_owned());
        if !valid || expected.as_deref() == Some("") {
            return Err(crate::with_code("SCF0111", format!(
                "`{text}` is not a condition; write `mail.enabled`, `!mail.enabled` or `mail.kind = smtp`"
            )));
        }
        Ok(Self {
            key: key.to_owned(),
            expected,
            negated,
        })
    }
}

impl std::fmt::Display for Condition {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.expected, self.negated) {
            (None, false) => formatter.write_str(&self.key),
            (None, true) => write!(formatter, "!{}", self.key),
            (Some(value), false) => write!(formatter, "{} = {value}", self.key),
            (Some(value), true) => write!(formatter, "{} != {value}", self.key),
        }
    }
}

/// What every kind of component can have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComponentOptions {
    /// Yields to another component of the same type.
    pub default: bool,
    /// Constructed even when nothing uses it.
    pub keep: bool,
    /// Position in an injected list.
    pub order: i32,
    /// How long one value lives.
    pub scope: ComponentScope,
    /// Used only with this configuration.
    pub when: Option<Condition>,
}

const EXPECTED: &str =
    "expected `default`, `keep`, `order = 10`, `scope = transient`, `scope = request` or `when = \"mail.enabled\"`";

impl ComponentOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        let mut options = Self::default();
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        for meta in metas {
            match &meta {
                Meta::Path(path) if path.is_ident("default") => options.default = true,
                Meta::Path(path) if path.is_ident("keep") => options.keep = true,
                Meta::NameValue(option) if option.path.is_ident("order") => {
                    options.order = integer(&option.value)?;
                }
                Meta::NameValue(option) if option.path.is_ident("scope") => {
                    options.scope = scope(&option.value)?;
                }
                Meta::NameValue(option) if option.path.is_ident("when") => {
                    let Expr::Lit(ExprLit {
                        lit: Lit::Str(text),
                        ..
                    }) = &option.value
                    else {
                        return Err(Error::new_spanned(
                            &option.value,
                            "a condition is text, such as `when = \"mail.enabled\"`",
                        ));
                    };
                    options.when = Some(
                        Condition::parse(&text.value())
                            .map_err(|message| Error::new(text.span(), message))?,
                    );
                }
                other => return Err(Error::new(other.span(), EXPECTED)),
            }
        }
        if options.scope == ComponentScope::Request
            && (options.default || options.when.is_some() || options.order != 0)
        {
            return Err(Error::new(
                proc_macro2::Span::call_site(),
                "a component with `scope = request` takes no other options",
            ));
        }
        Ok(options)
    }

    pub(crate) fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// The options of `#[repository(...)]`: those of a component and the database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// The type in `scafra::data`, when it is not the default database.
    pub driver: Option<&'static str>,
    /// Where the migrations of its database are, when that is not the main one.
    pub migrations: Option<syn::LitStr>,
}

impl RepositoryOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let mut driver = None;
        let mut migrations = None;
        let mut others = Vec::new();
        for meta in metas {
            let name = match &meta {
                Meta::Path(path) if path.is_ident("postgres") => "Postgres",
                Meta::Path(path) if path.is_ident("mysql") => "MySql",
                Meta::Path(path) if path.is_ident("sqlite") => "Sqlite",
                Meta::NameValue(syn::MetaNameValue {
                    path,
                    value:
                        Expr::Lit(ExprLit {
                            lit: Lit::Str(directory),
                            ..
                        }),
                    ..
                }) if path.is_ident("migrations") => {
                    migrations = Some(directory.clone());
                    continue;
                }
                _ => {
                    others.push(meta);
                    continue;
                }
            };
            if driver.replace(name).is_some() {
                return Err(Error::new_spanned(meta, "a repository uses one database"));
            }
        }
        Ok(Self {
            component: ComponentOptions::parse(quote::quote!(#(#others),*))?,
            driver,
            migrations,
        })
    }

    pub(crate) fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// The options of `#[http_client(...)]`: the name of the client in the
/// configuration, its address, and those of a component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// The name of the trait in small letters when it is not written.
    pub name: Option<syn::LitStr>,
    /// The address, unless the configuration has one.
    pub url: Option<syn::LitStr>,
}

impl ClientOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str = "expected `#[http_client(\"payments\")]`, which can have `url = \"https://...\"` and the options of a component";
        let parts = syn::punctuated::Punctuated::<Expr, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let text = |value: &Expr| match value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) => Ok(text.clone()),
            other => Err(Error::new_spanned(other, EXPECTED)),
        };
        let mut options = Self::default();
        let mut others = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            match part {
                Expr::Lit(_) if index == 0 => options.name = Some(text(part)?),
                Expr::Assign(option) if matches!(&*option.left, Expr::Path(path) if path.path.is_ident("url")) =>
                {
                    options.url = Some(text(&option.right)?);
                }
                other => others.push(other),
            }
        }
        options.component = ComponentOptions::parse(quote::quote!(#(#others),*))?;
        Ok(options)
    }

    pub(crate) fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// The options of `#[on_event(...)]`: those of a component and the phase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// Runs when the transaction has been saved.
    pub after_commit: bool,
    /// Runs beside the work, which does not wait for it.
    pub background: bool,
}

impl EventOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str =
            "expected `after_commit`, `background`, `order = 10` or `when = \"mail.enabled\"`";
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let mut options = Self::default();
        let mut others = Vec::new();
        for meta in metas {
            match &meta {
                Meta::Path(path) if path.is_ident("after_commit") => options.after_commit = true,
                Meta::Path(path) if path.is_ident("background") => options.background = true,
                Meta::NameValue(option)
                    if option.path.is_ident("order") || option.path.is_ident("when") =>
                {
                    others.push(meta);
                }
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            }
        }
        options.component = ComponentOptions::parse(quote::quote!(#(#others),*))?;
        Ok(options)
    }

    pub(crate) fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// `#[scheduled(...)]`: when the function runs, and the options of a component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduledOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// When it runs.
    pub cron: Option<syn::LitStr>,
    /// How often it runs, from start to start.
    pub every: Option<Expr>,
    /// How long to wait after it ended.
    pub delay: Option<Expr>,
    /// The time zone of `cron`.
    pub timezone: Option<syn::LitStr>,
    /// The name in the configuration and the metrics.
    pub name: Option<syn::LitStr>,
    /// What happens when it still runs at the next time.
    pub overlap: Option<syn::Ident>,
    /// What happens when its time passed while nothing ran.
    pub missed: Option<syn::Ident>,
    /// One instance only does it.
    pub lock: bool,
}

impl ScheduledOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str = "expected `cron = \"0 3 * * *\"`, `every = \"30s\"`, `delay = \"30s\"`, `timezone = \"Europe/Copenhagen\"`, `lock`, `overlap = skip`, `missed = once`, `name = \"...\"` or `when = \"...\"`";
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens.clone())
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let text = |value: &Expr| match value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) => Ok(Some(text.clone())),
            _ => Err(Error::new_spanned(value, "expected a text in quotes")),
        };
        let word = |value: &Expr, words: &[&str]| match value {
            Expr::Path(path) if words.iter().any(|word| path.path.is_ident(word)) => {
                Ok(path.path.get_ident().cloned())
            }
            _ => Err(Error::new_spanned(
                value,
                format!("expected `{}`", words.join("`, `")),
            )),
        };
        let mut options = Self::default();
        for meta in metas {
            match &meta {
                Meta::Path(path) if path.is_ident("lock") => options.lock = true,
                Meta::NameValue(option) => {
                    let name = option.path.get_ident().map(ToString::to_string);
                    let value = &option.value;
                    match name.as_deref() {
                        Some("cron") => options.cron = text(value)?,
                        Some("every") => options.every = Some(value.clone()),
                        Some("delay") => options.delay = Some(value.clone()),
                        Some("timezone") => options.timezone = text(value)?,
                        Some("name") => options.name = text(value)?,
                        Some("overlap") => {
                            options.overlap = word(value, &["skip", "queue", "parallel"])?;
                        }
                        Some("missed") => options.missed = word(value, &["once", "skip", "all"])?,
                        Some("when") => {
                            options.component = ComponentOptions::parse(quote::quote!(#meta))?;
                        }
                        _ => return Err(Error::new_spanned(meta, EXPECTED)),
                    }
                }
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            }
        }
        let schedules = usize::from(options.cron.is_some())
            + usize::from(options.every.is_some())
            + usize::from(options.delay.is_some());
        if schedules != 1 {
            return Err(Error::new_spanned(
                tokens,
                "a job needs one of `cron = \"0 3 * * *\"`, `every = \"30s\"` and `delay = \"30s\"`",
            ));
        }
        if let (Some(timezone), None) = (&options.timezone, &options.cron) {
            return Err(Error::new(
                timezone.span(),
                "`timezone` belongs to `cron`; the others count from when they ran",
            ));
        }
        Ok(options)
    }

    fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            meta => Self::parse(quote::quote_spanned!(syn::spanned::Spanned::span(meta)=>)),
        }
    }
}

/// `#[job(...)]`: how a job from the queue runs, and the options of a component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// The name in the table of jobs.
    pub name: Option<syn::LitStr>,
    /// How often it is tried again.
    pub retries: Option<syn::LitInt>,
    /// How many run at the same time in this process.
    pub concurrency: Option<syn::LitInt>,
    /// How long one may take.
    pub timeout: Option<Expr>,
}

impl JobOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str = "expected `retries = 5`, `concurrency = 2`, `timeout = \"10m\"`, `name = \"...\"` or `when = \"...\"`";
        let metas = syn::punctuated::Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let mut options = Self::default();
        for meta in metas {
            let name = meta.path.get_ident().map(ToString::to_string);
            match (name.as_deref(), &meta.value) {
                (
                    Some("name"),
                    Expr::Lit(ExprLit {
                        lit: Lit::Str(text),
                        ..
                    }),
                ) => options.name = Some(text.clone()),
                (
                    Some("retries"),
                    Expr::Lit(ExprLit {
                        lit: Lit::Int(number),
                        ..
                    }),
                ) => {
                    number.base10_parse::<u32>()?;
                    options.retries = Some(number.clone());
                }
                (
                    Some("concurrency"),
                    Expr::Lit(ExprLit {
                        lit: Lit::Int(number),
                        ..
                    }),
                ) => {
                    if number.base10_parse::<usize>()? == 0 {
                        return Err(Error::new(number.span(), "at least 1"));
                    }
                    options.concurrency = Some(number.clone());
                }
                (Some("timeout"), value) => options.timeout = Some(value.clone()),
                (Some("when"), _) => {
                    options.component = ComponentOptions::parse(quote::quote!(#meta))?;
                }
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            }
        }
        Ok(options)
    }

    fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// `#[on_message(...)]`: how messages are taken, and the options of a component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// The name in the metrics.
    pub name: Option<syn::LitStr>,
    /// Those with the same group share the messages.
    pub group: Option<syn::LitStr>,
    /// How many run at the same time in this process.
    pub concurrency: Option<syn::LitInt>,
    /// How often a message is tried again.
    pub retries: Option<syn::LitInt>,
    /// A message that comes twice is handled once.
    pub once: bool,
}

impl MessageOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str = "expected `group = \"mail\"`, `concurrency = 4`, `retries = 5`, `once`, `name = \"...\"` or `when = \"...\"`";
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let mut options = Self::default();
        for meta in metas {
            let option = match &meta {
                Meta::Path(path) if path.is_ident("once") => {
                    options.once = true;
                    continue;
                }
                Meta::NameValue(option) => option,
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            };
            let name = option.path.get_ident().map(ToString::to_string);
            let literal = match &option.value {
                Expr::Lit(ExprLit { lit, .. }) => Some(lit.clone()),
                _ => None,
            };
            match (name.as_deref(), literal) {
                (Some("name"), Some(Lit::Str(text))) => options.name = Some(text),
                (Some("group"), Some(Lit::Str(text))) => options.group = Some(text),
                (Some("concurrency"), Some(Lit::Int(number))) => {
                    if !(1..=10_000).contains(&number.base10_parse::<usize>()?) {
                        return Err(Error::new(number.span(), "from 1 to 10000"));
                    }
                    options.concurrency = Some(number);
                }
                (Some("retries"), Some(Lit::Int(number))) => {
                    number.base10_parse::<u32>()?;
                    options.retries = Some(number);
                }
                (Some("when"), _) => {
                    options.component = ComponentOptions::parse(quote::quote!(#meta))?;
                }
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            }
        }
        Ok(options)
    }

    fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// `#[tool(...)]`: what an agent is told, who may call, and the options of a
/// component.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolOptions {
    /// What every component can have.
    pub component: ComponentOptions,
    /// The name for agents.
    pub name: Option<syn::LitStr>,
    /// It changes nothing.
    pub read_only: bool,
    /// It removes or overwrites something.
    pub destructive: bool,
    /// A second call with the same input does nothing more.
    pub idempotent: bool,
    /// The caller has one of these.
    pub roles: Vec<syn::LitStr>,
    /// The caller has all of these.
    pub scopes: Vec<syn::LitStr>,
}

impl ToolOptions {
    /// Reads what is written in the attribute.
    pub fn parse(tokens: proc_macro2::TokenStream) -> Result<Self> {
        const EXPECTED: &str = "expected `read_only`, `destructive`, `idempotent`, `roles(\"...\")`, `scopes(\"...\")`, `name = \"...\"` or `when = \"...\"`";
        let metas = syn::punctuated::Punctuated::<Meta, Token![,]>::parse_terminated
            .parse2(tokens)
            .map_err(|error| Error::new(error.span(), EXPECTED))?;
        let mut options = Self::default();
        for meta in &metas {
            let name = meta.path().get_ident().map(ToString::to_string);
            match (name.as_deref(), meta) {
                (Some("read_only"), Meta::Path(_)) => options.read_only = true,
                (Some("destructive"), Meta::Path(_)) => options.destructive = true,
                (Some("idempotent"), Meta::Path(_)) => options.idempotent = true,
                (Some(list @ ("roles" | "scopes")), Meta::List(values)) => {
                    let values = values.parse_args_with(
                        syn::punctuated::Punctuated::<syn::LitStr, Token![,]>::parse_terminated,
                    )?;
                    if values.is_empty() || values.iter().any(|value| value.value().is_empty()) {
                        return Err(Error::new_spanned(meta, EXPECTED));
                    }
                    let kept = if list == "roles" {
                        &mut options.roles
                    } else {
                        &mut options.scopes
                    };
                    kept.extend(values);
                }
                (Some("name"), Meta::NameValue(option)) => {
                    let Expr::Lit(ExprLit {
                        lit: Lit::Str(text),
                        ..
                    }) = &option.value
                    else {
                        return Err(Error::new_spanned(meta, EXPECTED));
                    };
                    let value = text.value();
                    let is_name = (1..=64).contains(&value.len())
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
                    if !is_name {
                        return Err(Error::new_spanned(
                            text,
                            "a name has 1 to 64 letters, digits, `_`, `-` and `.`",
                        ));
                    }
                    options.name = Some(text.clone());
                }
                (Some("when"), Meta::NameValue(_)) => {
                    options.component = ComponentOptions::parse(quote::quote!(#meta))?;
                }
                _ => return Err(Error::new_spanned(meta, EXPECTED)),
            }
        }
        if options.read_only && options.destructive {
            return Err(Error::new_spanned(
                metas,
                "a tool with `read_only` changes nothing, so it cannot be `destructive`",
            ));
        }
        Ok(options)
    }

    fn of(attribute: &syn::Attribute) -> Result<Self> {
        match &attribute.meta {
            Meta::List(list) => Self::parse(list.tokens.clone()),
            _ => Ok(Self::default()),
        }
    }
}

/// Functions that a component calls when there is work for them.
pub(crate) struct HandlerKind {
    pub(crate) attribute: &'static str,
    /// The component. The generated companion of the function adds it there.
    pub(crate) registrar: &'static str,
    /// The first argument is the work, and the others are injected.
    pub(crate) receives: bool,
    pub(crate) component: fn(&syn::Attribute) -> Result<ComponentOptions>,
}

pub(crate) const HANDLERS: &[HandlerKind] = &[
    HandlerKind {
        attribute: "scheduled",
        registrar: "::scafra::jobs::Jobs",
        receives: false,
        component: |attribute| ScheduledOptions::of(attribute).map(|options| options.component),
    },
    HandlerKind {
        attribute: "job",
        registrar: "::scafra::queue::JobQueue",
        receives: true,
        component: |attribute| JobOptions::of(attribute).map(|options| options.component),
    },
    HandlerKind {
        attribute: "on_message",
        registrar: "::scafra_messaging::Messages",
        receives: true,
        component: |attribute| MessageOptions::of(attribute).map(|options| options.component),
    },
    HandlerKind {
        attribute: "tool",
        registrar: "::scafra_mcp::Tools",
        receives: true,
        component: |attribute| ToolOptions::of(attribute).map(|options| options.component),
    },
];

impl HandlerKind {
    /// What the companion takes before the arguments of the function.
    pub(crate) fn needs(&self, attributes: &[syn::Attribute]) -> Result<Vec<syn::Type>> {
        let mut types = vec![syn::parse_str(self.registrar)?];
        if self.attribute == "scheduled" {
            let attribute = crate::parser::find_attribute(attributes, self.attribute);
            if attribute.is_some_and(|attribute| {
                ScheduledOptions::of(attribute).is_ok_and(|options| options.lock)
            }) {
                types.push(syn::parse_str(
                    "::std::sync::Arc<dyn ::scafra::jobs::JobLock>",
                )?);
            }
        }
        Ok(types)
    }
}

fn integer(value: &Expr) -> Result<i32> {
    match value {
        Expr::Lit(ExprLit {
            lit: Lit::Int(value),
            ..
        }) => value.base10_parse(),
        Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr,
            ..
        }) => integer(expr).map(|value| -value),
        _ => Err(Error::new_spanned(value, "`order` is a number")),
    }
}

fn scope(value: &Expr) -> Result<ComponentScope> {
    let name = match value {
        Expr::Path(path) => path.path.get_ident().map(ToString::to_string),
        Expr::Lit(ExprLit {
            lit: Lit::Str(name),
            ..
        }) => Some(name.value()),
        _ => None,
    };
    match name.as_deref() {
        Some("singleton") => Ok(ComponentScope::Singleton),
        Some("transient") => Ok(ComponentScope::Transient),
        Some("request") => Ok(ComponentScope::Request),
        _ => Err(Error::new_spanned(
            value,
            "`scope` is `singleton`, `transient` or `request`",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_keep_their_meaning_as_text() {
        for text in [
            "mail.enabled",
            "!mail.enabled",
            "mail.kind = smtp",
            "mail.kind != smtp",
        ] {
            let condition = Condition::parse(text).unwrap();
            assert_eq!(condition.to_string(), text);
        }
        for text in ["", "a..b", "a b", "mail.kind = "] {
            assert!(Condition::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn unknown_options_list_the_known_ones() {
        let options =
            ComponentOptions::parse(quote::quote!(default, order = -3, when = "a.b")).unwrap();
        assert!(options.default);
        assert_eq!(options.order, -3);
        let error = ComponentOptions::parse(quote::quote!(primary)).unwrap_err();
        assert!(error.to_string().contains("`default`"));
    }
}
