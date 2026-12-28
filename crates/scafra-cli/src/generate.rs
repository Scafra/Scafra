//! `scafra generate`: code that belongs to the developer from the first line.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{bail, Context, Result};

use crate::{cli::Generate, project::Project};

mod pages;

pub(crate) fn generate(project: &Project, what: &Generate) -> Result<()> {
    let mut project = project.clone();
    match what {
        Generate::Resource {
            name,
            fields,
            html: false,
        } => resource(&mut project, name, fields),
        Generate::Resource { name, fields, .. } => pages::resource(project, name, fields),
        Generate::Service { name } => service(&mut project, name),
        Generate::Repository { name, fields } => repository(&mut project, name, fields),
        Generate::Job { name } => job(&mut project, name),
        Generate::Migration { name } => {
            let name = Name::of(name)?;
            let path = migration(&project, &name.snake, "-- Write the change here.\n")?;
            println!("Created {path}\nRun it: scafra db migrate");
            Ok(())
        }
        Generate::FromOpenapi { file, name } => {
            let name = Name::of(name)?;
            crate::api::routes(&mut project, file, &name.snake)
        }
        Generate::Test { name } => test(&mut project, name),
    }
}

/// `order line`, `order-line` and `OrderLine` are the same name.
struct Name {
    snake: String,
    pascal: String,
    /// `order_lines`
    many: String,
    /// `OrderLines`
    many_pascal: String,
    /// `order line`
    words: String,
    /// `an` or `a`
    article: &'static str,
}

impl Name {
    fn of(given: &str) -> Result<Self> {
        let mut snake = String::new();
        let mut previous_is_lower = false;
        for character in given.chars() {
            if character.is_ascii_uppercase() {
                if previous_is_lower {
                    snake.push('_');
                }
                snake.push(character.to_ascii_lowercase());
            } else if character.is_ascii_lowercase() || character.is_ascii_digit() {
                snake.push(character);
            } else if matches!(character, '-' | '_' | ' ') {
                if !snake.is_empty() && !snake.ends_with('_') {
                    snake.push('_');
                }
            } else {
                bail!("`{given}` is not a name; use letters, digits and `-`");
            }
            previous_is_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        }
        let snake = snake.trim_end_matches('_').to_owned();
        if !snake.starts_with(|first: char| first.is_ascii_lowercase()) {
            bail!("`{given}` is not a name; it must start with a letter");
        }
        if KEYWORDS.contains(&snake.as_str()) {
            bail!("`{snake}` is a word in Rust; choose another name");
        }
        let many = plural(&snake);
        Ok(Self {
            pascal: pascal(&snake),
            many_pascal: pascal(&many),
            many,
            words: snake.replace('_', " "),
            article: if snake.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            },
            snake,
        })
    }
}

/// A new component is not used yet, and that is no mistake.
pub(crate) const UNUSED: &str =
    "#[allow(dead_code, reason = \"remove this when something uses it\")]";

pub(crate) const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "main", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Words that at least one of the databases does not accept as a column.
const SQL_WORDS: &[&str] = &[
    "all",
    "and",
    "any",
    "asc",
    "between",
    "by",
    "case",
    "check",
    "collate",
    "column",
    "condition",
    "constraint",
    "create",
    "cross",
    "default",
    "delete",
    "desc",
    "describe",
    "distinct",
    "drop",
    "end",
    "except",
    "exists",
    "fetch",
    "foreign",
    "from",
    "function",
    "grant",
    "group",
    "groups",
    "having",
    "index",
    "inner",
    "insert",
    "intersect",
    "interval",
    "into",
    "is",
    "join",
    "key",
    "keys",
    "left",
    "like",
    "limit",
    "lock",
    "natural",
    "not",
    "null",
    "offset",
    "on",
    "option",
    "or",
    "order",
    "outer",
    "primary",
    "range",
    "rank",
    "read",
    "references",
    "right",
    "row",
    "rows",
    "select",
    "set",
    "some",
    "system",
    "table",
    "then",
    "to",
    "union",
    "unique",
    "update",
    "usage",
    "user",
    "using",
    "values",
    "when",
    "window",
    "with",
    "write",
];

/// `listTasks`, `list-tasks` and `GET /list/tasks` in snake case. What is not a
/// letter or a digit separates words.
pub(crate) fn snake(text: &str) -> String {
    let mut snake = String::new();
    let letters = text.chars().collect::<Vec<_>>();
    for (index, letter) in letters.iter().enumerate() {
        let before = index.checked_sub(1).map(|before| letters[before]);
        let after = letters.get(index + 1);
        if !letter.is_ascii_alphanumeric() {
            if !snake.is_empty() && !snake.ends_with('_') {
                snake.push('_');
            }
            continue;
        }
        // Between `t` and `T` in `listTasks`, and before `S` in `HTTPServer`.
        let begins = letter.is_ascii_uppercase()
            && before.is_some_and(|before| {
                before.is_ascii_lowercase()
                    || before.is_ascii_digit()
                    || (before.is_ascii_uppercase() && after.is_some_and(char::is_ascii_lowercase))
            });
        if begins && !snake.ends_with('_') {
            snake.push('_');
        }
        snake.push(letter.to_ascii_lowercase());
    }
    snake.trim_end_matches('_').to_owned()
}

pub(crate) fn pascal(snake: &str) -> String {
    snake
        .split('_')
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_ascii_uppercase().to_string() + characters.as_str()
            })
        })
        .collect()
}

/// English, and only the regular words. The code is yours, so rename it when
/// the word is not regular.
fn plural(word: &str) -> String {
    let consonant_before_y = word
        .strip_suffix('y')
        .is_some_and(|start| !start.ends_with(['a', 'e', 'i', 'o', 'u']));
    if consonant_before_y {
        format!("{}ies", &word[..word.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|ending| word.ends_with(ending))
    {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// The other way round. Words that are not regular stay as they are.
pub(crate) fn singular(word: &str) -> String {
    if let Some(start) = word.strip_suffix("ies").filter(|start| start.len() > 1) {
        return format!("{start}y");
    }
    let two = ["sses", "xes", "zes", "ches", "shes"];
    if two.iter().any(|ending| word.ends_with(ending)) {
        return word[..word.len() - 2].to_owned();
    }
    let keeps_s = ["ss", "us", "is"]
        .iter()
        .any(|ending| word.ends_with(ending));
    match word.strip_suffix('s') {
        Some(start) if !keeps_s && start.len() > 1 => start.to_owned(),
        _ => word.to_owned(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Database {
    Postgres,
    Mysql,
    Sqlite,
}

impl Database {
    fn of(project: &Project) -> Result<Self> {
        // The order in which Scafra chooses the main database.
        if project.has_feature("postgres") || project.has_feature("starter-api") {
            Ok(Self::Postgres)
        } else if project.has_feature("mysql") {
            Ok(Self::Mysql)
        } else if project.has_feature("sqlite") {
            Ok(Self::Sqlite)
        } else {
            bail!("the application has no database; run `scafra add postgres` (or mysql, sqlite) first")
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::Postgres => "bigint generated always as identity primary key",
            Self::Mysql => "bigint auto_increment primary key",
            Self::Sqlite => "integer primary key",
        }
    }
}

struct Kind {
    name: &'static str,
    rust: &'static str,
    /// For PostgreSQL, MySQL and SQLite.
    sql: [&'static str; 3],
    validate: Option<&'static str>,
    /// A value for the test.
    sample: &'static str,
    feature: Option<&'static str>,
}

const KINDS: &[Kind] = &[
    Kind {
        name: "string",
        rust: "String",
        sql: ["text", "varchar(200)", "text"],
        validate: Some("length(min = 1, max = 200)"),
        sample: "\"first\".to_owned()",
        feature: None,
    },
    Kind {
        name: "text",
        rust: "String",
        sql: ["text", "text", "text"],
        validate: Some("length(max = 10000)"),
        sample: "\"first\".to_owned()",
        feature: None,
    },
    Kind {
        name: "i32",
        rust: "i32",
        sql: ["integer", "integer", "integer"],
        validate: None,
        sample: "1",
        feature: None,
    },
    Kind {
        name: "i64",
        rust: "i64",
        sql: ["bigint", "bigint", "integer"],
        validate: None,
        sample: "1",
        feature: None,
    },
    Kind {
        name: "f64",
        rust: "f64",
        sql: ["double precision", "double", "real"],
        validate: None,
        sample: "1.5",
        feature: None,
    },
    Kind {
        name: "bool",
        rust: "bool",
        sql: ["boolean", "boolean", "boolean"],
        validate: None,
        sample: "true",
        feature: None,
    },
    Kind {
        name: "uuid",
        rust: "Uuid",
        sql: ["uuid", "binary(16)", "blob"],
        validate: None,
        sample: "Uuid::from_u128(1)",
        feature: Some("uuid"),
    },
    Kind {
        name: "date",
        rust: "NaiveDate",
        sql: ["date", "date", "text"],
        validate: None,
        sample: "NaiveDate::default()",
        feature: Some("chrono"),
    },
    Kind {
        name: "datetime",
        rust: "DateTime<Utc>",
        sql: ["timestamptz", "datetime(6)", "text"],
        validate: None,
        sample: "DateTime::<Utc>::default()",
        feature: Some("chrono"),
    },
];

struct Field {
    name: String,
    kind: &'static Kind,
    optional: bool,
}

impl Field {
    fn all(given: &[String]) -> Result<Vec<Self>> {
        let mut fields = Vec::<Self>::new();
        for given in given {
            let field = Self::of(given)?;
            if fields.iter().any(|known| known.name == field.name) {
                bail!("the field `{}` is written twice", field.name);
            }
            fields.push(field);
        }
        Ok(fields)
    }

    fn of(given: &str) -> Result<Self> {
        let Some((name, kind)) = given.split_once(':') else {
            bail!("write the field `{given}` with a type, for example `{given}:string`");
        };
        let name = Name::of(name)?.snake;
        if name == "id" {
            bail!("`id` is always there; leave it out");
        }
        if SQL_WORDS.contains(&name.as_str()) {
            bail!("`{name}` is a word in SQL; choose another name for the field");
        }
        let (kind, optional) = match kind.strip_suffix('?') {
            Some(kind) => (kind, true),
            None => (kind, false),
        };
        let Some(kind) = KINDS.iter().find(|known| known.name == kind) else {
            bail!(
                "`{kind}` is not a type; use {}",
                KINDS
                    .iter()
                    .map(|kind| kind.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        };
        Ok(Self {
            name,
            kind,
            optional,
        })
    }

    fn rust(&self) -> String {
        if self.optional {
            format!("Option<{}>", self.kind.rust)
        } else {
            self.kind.rust.to_owned()
        }
    }

    fn sample(&self) -> String {
        if self.optional {
            format!("Some({})", self.kind.sample)
        } else {
            self.kind.sample.to_owned()
        }
    }
}

/// One line for each field.
fn lines(fields: &[Field], line: impl Fn(&Field) -> String) -> String {
    fields.iter().map(line).collect()
}

fn imports(fields: &[Field]) -> String {
    let has = |name: &str| fields.iter().any(|field| field.kind.name == name);
    let chrono = match (has("date"), has("datetime")) {
        (true, true) => Some("chrono::{DateTime, NaiveDate, Utc}"),
        (true, false) => Some("chrono::NaiveDate"),
        (false, true) => Some("chrono::{DateTime, Utc}"),
        (false, false) => None,
    };
    let data = match (chrono, has("uuid")) {
        (Some(chrono), true) => format!("{{{chrono}, uuid::Uuid}}"),
        (Some(chrono), false) => chrono.to_owned(),
        (None, true) => "uuid::Uuid".to_owned(),
        (None, false) => return "use scafra::prelude::*;\n".to_owned(),
    };
    format!("use scafra::{{data::{data}, prelude::*}};\n")
}

fn add_field_features(project: &mut Project, fields: &[Field]) -> Result<()> {
    for feature in fields.iter().filter_map(|field| field.kind.feature) {
        project.add_feature(feature)?;
    }
    project.add_dependency("serde", "1", &["derive"]);
    Ok(())
}

/// Writes a file that belongs to the application, and never replaces one.
pub(crate) fn write(project: &Project, name: &str, text: &str) -> Result<String> {
    let relative = if project.finds_modules() {
        format!("src/main/{name}.rs")
    } else {
        format!("src/{name}.rs")
    };
    let path = project.root().join(&relative);
    if path.exists() {
        bail!("{relative} exists already; nothing was changed");
    }
    fs::write(&path, text).with_context(|| format!("could not write {}", path.display()))?;
    if !project.finds_modules() {
        project.add_module(name, false)?;
    }
    format(&path);
    println!("Created {relative}");
    Ok(relative)
}

/// Long names and many fields make other lines than the templates. Without
/// rustfmt the code works too.
pub(crate) fn format(path: &Path) {
    let _ = Command::new("rustfmt")
        .args(["--edition", "2021"])
        .arg(path)
        .stderr(Stdio::null())
        .status();
}

fn migration(project: &Project, name: &str, sql: &str) -> Result<String> {
    let directory = project.root().join("migrations");
    fs::create_dir_all(&directory).context("could not create migrations")?;
    let mut last = 0;
    let mut width = 4;
    for entry in fs::read_dir(&directory).context("could not read migrations")? {
        let file = entry?.file_name();
        let Some((number, _)) = file.to_str().and_then(|file| file.split_once('_')) else {
            continue;
        };
        if let Ok(value) = number.parse::<u64>() {
            if value >= last {
                last = value;
                width = number.len();
            }
        }
    }
    let relative = PathBuf::from("migrations").join(format!("{:0width$}_{name}.sql", last + 1));
    fs::write(project.root().join(&relative), sql)
        .with_context(|| format!("could not write {}", relative.display()))?;
    Ok(relative.display().to_string())
}

/// Whether a migration creates the table.
fn has_table(project: &Project, table: &str) -> Result<bool> {
    let directory = project.root().join("migrations");
    if !directory.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(&directory).context("could not read migrations")? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "sql") {
            continue;
        }
        let sql = fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        if creates_table(&sql, table) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn creates_table(sql: &str, table: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    sql.match_indices("create table").any(|(start, found)| {
        let rest = sql[start + found.len()..].trim_start();
        let rest = rest
            .strip_prefix("if not exists")
            .map_or(rest, str::trim_start);
        rest.trim_start_matches(['"', '`'])
            .strip_prefix(table)
            .is_some_and(|after| {
                !after.starts_with(|character: char| {
                    character.is_ascii_alphanumeric() || character == '_'
                })
            })
    })
}

fn entity(name: &Name, fields: &[Field], has_openapi: bool, serde: bool) -> String {
    let mut derives = vec!["Debug", "Clone"];
    if serde {
        derives.extend(["Serialize", "Deserialize"]);
    }
    derives.push("Entity");
    if has_openapi {
        derives.push("Schema");
    }
    format!(
        "#[derive({})]\n#[entity(table = \"{}\")]\npub struct {} {{\n    #[id]\n    pub id: i64,\n{}}}\n",
        derives.join(", "),
        name.many,
        name.pascal,
        lines(fields, |field| format!(
            "    pub {}: {},\n",
            field.name,
            field.rust()
        )),
    )
}

pub(crate) fn has_openapi(project: &Project) -> bool {
    project.has_feature("openapi") || project.has_feature("starter-api")
}

fn resource(project: &mut Project, name: &str, fields: &[String]) -> Result<()> {
    let name = Name::of(name)?;
    let fields = Field::all(fields)?;
    if fields.is_empty() {
        bail!(
            "name at least one field: scafra generate resource {} name:string",
            name.snake
        );
    }
    let database = Database::of(project)?;
    if !project.has_web() {
        bail!("the application has no web server; use `scafra generate repository`, or add the feature `web`");
    }
    let has_openapi = has_openapi(project);
    add_field_features(project, &fields)?;
    project.add_test_support()?;

    let Name {
        snake,
        pascal,
        many,
        many_pascal,
        words,
        article,
    } = &name;
    let input_derives = if has_openapi {
        "Debug, Serialize, Deserialize, Validate, Schema"
    } else {
        "Debug, Serialize, Deserialize, Validate"
    };
    let text = format!(
        r#"{imports}use serde::{{Deserialize, Serialize}};

{entity}
/// `Crud` gives insert, find, get, update, delete, list and count.
#[repository]
pub trait {many_pascal}: Crud<{pascal}, i64> {{}}

/// What a client sends to add or change {article} {words}.
#[derive({input_derives})]
pub struct {pascal}Input {{
{input_fields}}}

impl {pascal}Input {{
    fn into_{snake}(self, id: i64) -> {pascal} {{
        {pascal} {{
            id,
{moves}        }}
    }}
}}

/// Lists {many_words}, one page at a time.
#[get("/{path}")]
async fn list(
    {many}: Arc<dyn {many_pascal}>,
    Query(page): Query<Page>,
) -> Result<Json<Slice<{pascal}>>> {{
    Ok(Json({many}.list(page).await?))
}}

/// Finds one {words}.
#[get("/{path}/{{id}}")]
async fn find({many}: Arc<dyn {many_pascal}>, Path(id): Path<i64>) -> Result<Json<{pascal}>> {{
    Ok(Json({many}.get(&id).await?))
}}

/// Adds {article} {words}.
#[post("/{path}")]
async fn add(
    {many}: Arc<dyn {many_pascal}>,
    Valid(input): Valid<Json<{pascal}Input>>,
) -> Result<Created<{pascal}>> {{
    let added = {many}.insert(input.into_{snake}(0)).await?;
    let location = format!("/{path}/{{}}", added.id);
    Ok(Created::new(added).at(location))
}}

/// Changes {article} {words}.
#[put("/{path}/{{id}}")]
async fn change(
    {many}: Arc<dyn {many_pascal}>,
    Path(id): Path<i64>,
    Valid(input): Valid<Json<{pascal}Input>>,
) -> Result<Json<{pascal}>> {{
    Ok(Json({many}.update(&input.into_{snake}(id)).await?))
}}

/// Removes {article} {words}.
#[delete("/{path}/{{id}}")]
async fn remove({many}: Arc<dyn {many_pascal}>, Path(id): Path<i64>) -> Result<NoContent> {{
    if {many}.delete(&id).await? {{
        Ok(NoContent)
    }} else {{
        Err(DataError::NotFound.into())
    }}
}}

#[cfg(test)]
mod tests {{
    use scafra::test::TestApp;

    use super::*;

    /// Runs in a database of its own.
    #[scafra::test]
    async fn {article}_{snake}_is_added_changed_and_removed(app: TestApp) {{
        let ada = app.as_user("ada");
        let input = {pascal}Input {{
{samples}        }};

        let added = ada.post("/{path}").json(&input).await;
        let added: {pascal} = added.assert_status(201).json();
        let address = format!("/{path}/{{}}", added.id);

        ada.put(&address).json(&input).await.assert_status(200);
        ada.get(&address).await.assert_status(200);
        ada.delete(&address).await.assert_status(204);
        ada.get(&address).await.assert_status(404);
    }}
}}
"#,
        imports = imports(&fields),
        entity = entity(&name, &fields, has_openapi, true),
        input_fields = lines(&fields, |field| {
            let rule = field
                .kind
                .validate
                .map(|rule| format!("    #[validate({rule})]\n"))
                .unwrap_or_default();
            format!("{rule}    pub {}: {},\n", field.name, field.rust())
        }),
        moves = lines(&fields, |field| format!(
            "            {0}: self.{0},\n",
            field.name
        )),
        samples = lines(&fields, |field| format!(
            "            {}: {},\n",
            field.name,
            field.sample()
        )),
        many_words = many.replace('_', " "),
        path = many.replace('_', "-"),
    );
    write(project, &name.snake, &text)?;
    create_table(project, many, &fields, database)?;
    project.save_manifest()?;
    println!("Test it: cargo test {snake}");
    Ok(())
}

/// Writes the migration that makes the table.
fn create_table(project: &Project, many: &str, fields: &[Field], database: Database) -> Result<()> {
    let columns = fields
        .iter()
        .map(|field| {
            format!(
                ",\n    {} {}{}",
                field.name,
                field.kind.sql[database as usize],
                if field.optional { "" } else { " not null" }
            )
        })
        .collect::<String>();
    let sql = format!(
        "create table {many} (\n    id {}{columns}\n);\n",
        database.id()
    );
    println!(
        "Created {}",
        migration(project, &format!("create_{many}"), &sql)?
    );
    Ok(())
}

fn repository(project: &mut Project, name: &str, fields: &[String]) -> Result<()> {
    let mut name = Name::of(name)?;
    if has_table(project, &name.snake)? {
        // `scafra generate repository products` for the table `products`:
        // its rows are a `Product`.
        let one = singular(&name.snake);
        if one != name.snake {
            name.pascal = pascal(&one);
            name.many_pascal = pascal(&name.snake);
        }
        name.many.clone_from(&name.snake);
    }
    let fields = Field::all(fields)?;
    Database::of(project)?;
    add_field_features(project, &fields)?;
    let text = format!(
        "{}\n{UNUSED}\n{}\n/// `Crud` gives insert, find, get, update, delete, list and count. Add your own\n/// queries with `#[query(\"select ...\")]`.\n#[repository]\n{UNUSED}\npub trait {}: Crud<{}, i64> {{}}\n",
        imports(&fields),
        entity(&name, &fields, false, false),
        name.many_pascal,
        name.pascal,
    );
    write(project, &name.snake, &text)?;
    project.save_manifest()
}

fn service(project: &mut Project, name: &str) -> Result<()> {
    let name = Name::of(name)?;
    // `scafra generate service checkout` and `checkout-service` both make
    // `CheckoutService`.
    let start = name.snake.strip_suffix("_service").unwrap_or(&name.snake);
    let (file, service) = (
        format!("{start}_service"),
        format!("{}Service", pascal(start)),
    );
    let text = format!(
        r#"use scafra::prelude::*;

/// Ask for it with `Arc<{service}>`. Its fields are injected.
#[service]
{UNUSED}
pub struct {service} {{}}

{UNUSED}
impl {service} {{
    pub fn greet(&self, name: &str) -> String {{
        format!("Hello, {{name}}")
    }}
}}

#[cfg(test)]
mod tests {{
    use super::*;

    #[test]
    fn a_service_is_an_ordinary_type() {{
        let service = {service} {{}};
        assert_eq!(service.greet("Ada"), "Hello, Ada");
    }}
}}
"#
    );
    write(project, &file, &text).map(drop)
}

fn job(project: &mut Project, name: &str) -> Result<()> {
    let name = Name::of(name)?;
    let text = format!(
        r#"use scafra::prelude::*;

/// Runs every hour. `#[scheduled(cron = "0 3 * * *")]` is every night at three,
/// and `lock` lets one instance of the application do it. Arguments are
/// injected: `orders: Arc<dyn Orders>`.
#[scheduled(every = "1h")]
async fn {snake}() -> Result<()> {{
    scafra::info!("{words} runs");
    Ok(())
}}

#[cfg(test)]
mod tests {{
    use scafra::test::TestApp;

    #[scafra::test]
    async fn {snake}_succeeds(app: TestApp) {{
        app.run_job("{snake}").await;
    }}
}}
"#,
        snake = name.snake,
        words = name.words,
    );
    project.add_feature("jobs")?;
    project.add_test_support()?;
    write(project, &name.snake, &text)?;
    project.save_manifest()
}

fn test(project: &mut Project, name: &str) -> Result<()> {
    let name = Name::of(name)?;
    let file = format!(
        "{}_test",
        name.snake.strip_suffix("_test").unwrap_or(&name.snake)
    );
    let text = format!(
        r#"#![cfg(test)]

use scafra::test::TestApp;

/// The application runs in the test, without a port. `#[scafra::test(server)]`
/// uses one.
#[scafra::test]
async fn {}(app: TestApp) {{
    // As a user who has signed in, so it is the same with `scafra add security`.
    app.as_user("ada").get("/no-such-page").await.assert_status(404);
}}
"#,
        name.snake
    );
    project.add_test_support()?;
    write(project, &file, &text)?;
    project.save_manifest()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_can_be_written_in_every_way() {
        for given in ["order line", "order-line", "OrderLine", "order_line"] {
            let name = Name::of(given).unwrap();
            assert_eq!(
                (
                    name.snake.as_str(),
                    name.pascal.as_str(),
                    name.many_pascal.as_str()
                ),
                ("order_line", "OrderLine", "OrderLines"),
                "{given}"
            );
        }
        for wrong in ["", "../x", "1st", "type", "a\"b"] {
            assert!(Name::of(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn regular_plurals() {
        for (one, many) in [
            ("category", "categories"),
            ("day", "days"),
            ("box", "boxes"),
            ("order", "orders"),
        ] {
            assert_eq!(plural(one), many);
            assert_eq!(singular(many), one);
        }
    }

    #[test]
    fn a_table_is_found_in_a_migration() {
        let sql = "-- Products\nCREATE TABLE IF NOT EXISTS \"products\" (id bigint);\ncreate table orders(id bigint);\n";
        assert!(creates_table(sql, "products"));
        assert!(creates_table(sql, "orders"));
        assert!(!creates_table(sql, "order"));
        assert!(!creates_table(sql, "product"));
    }

    #[test]
    fn fields_have_a_known_type_and_a_free_name() {
        assert!(Field::of("price:i64?").unwrap().optional);
        for wrong in ["price", "price:money", "order:i64", "id:i64"] {
            assert!(Field::of(wrong).is_err(), "{wrong}");
        }
    }
}
