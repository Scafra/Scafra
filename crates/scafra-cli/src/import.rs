//! `scafra db import`: entities and repositories from a database that exists.
//! The database is only read.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::{
    generate::{pascal, singular, write, KEYWORDS, UNUSED},
    project::{ask, Project},
};

struct Column {
    name: String,
    kind: String,
    written: String,
    nullable: bool,
    origin: String,
    key: u64,
    /// The table and the column that it refers to.
    parent: Option<(String, String)>,
    choices: Vec<String>,
}

struct Table {
    name: String,
    columns: Vec<Column>,
}

/// How a column becomes a field.
struct Field {
    rust: String,
    attribute: Option<String>,
    feature: Option<&'static str>,
}

/// The names of one table in the code.
struct Names {
    module: String,
    entity: String,
    repository: String,
}

/// Tables of Scafra, which it reads itself.
fn is_internal(table: &str) -> bool {
    table.starts_with("scafra_") || table == "_sqlx_migrations"
}

pub(crate) fn import(project: &Project, wanted: &[String], bin: Option<&str>) -> Result<()> {
    let answer = ask(bin, "scafra:tables", "columns")?;
    let dialect = answer["dialect"].as_str().unwrap_or_default().to_owned();
    let tables = read(&answer)?;
    if let Some(unknown) = wanted
        .iter()
        .find(|name| !tables.iter().any(|table| table.name == **name))
    {
        let known = tables.iter().map(|table| table.name.as_str());
        bail!(
            "the database has no table `{unknown}`; it has {}",
            known.collect::<Vec<_>>().join(", ")
        );
    }
    let names = names(&tables);
    let chosen = tables
        .iter()
        .filter(|table| wanted.is_empty() || wanted.contains(&table.name))
        .collect::<Vec<_>>();
    if chosen.is_empty() {
        bail!("the database has no tables");
    }

    let mut project = project.clone();
    let mut enums = BTreeMap::new();
    let mut files = Vec::new();
    for table in &chosen {
        let source = Source {
            dialect: &dialect,
            tables: &tables,
            chosen: &chosen,
            names: &names,
        };
        let (text, features) = source.table(table, &mut enums)?;
        for feature in features {
            project.add_feature(feature)?;
        }
        files.push((names[&table.name].module.clone(), text));
    }
    if !enums.is_empty() {
        let text = enums.values().cloned().collect::<Vec<_>>().join("\n");
        let imports = "use scafra::prelude::*;\nuse serde::{Deserialize, Serialize};\n\n";
        files.push(("choices".to_owned(), format!("{imports}{text}")));
    }
    let (mut made, mut kept) = (0, 0);
    for (name, text) in files {
        // A second import adds the tables that are new.
        if project.has_module(&name) {
            println!("Kept {name}.rs, which exists already");
            kept += 1;
        } else {
            write(&project, &name, &text)?;
            made += 1;
        }
    }
    project.add_dependency("serde", "1", &["derive"]);
    if chosen.iter().any(|table| table.has_json()) {
        project.add_dependency("serde_json", "1", &[]);
    }
    project.save_manifest()?;
    println!("{made} file(s) written, {kept} kept. The database was not changed.");
    Ok(())
}

fn read(answer: &Value) -> Result<Vec<Table>> {
    let mut tables = Vec::<Table>::new();
    for column in answer["columns"].as_array().into_iter().flatten() {
        let text = |name: &str| column[name].as_str().map(str::to_owned);
        let table = text("table").context("a column without a table")?;
        if is_internal(&table) {
            continue;
        }
        if tables.last().is_none_or(|last| last.name != table) {
            tables.push(Table {
                name: table,
                columns: Vec::new(),
            });
        }
        let kind = text("kind").unwrap_or_default();
        let written = text("written").unwrap_or_default();
        let choices = if kind == "enum" {
            choices_of_mysql(&written)
        } else {
            let choices = text("choices").unwrap_or_default();
            serde_json::from_str(&choices).unwrap_or_default()
        };
        let parent = text("parent").unwrap_or_default();
        let column = Column {
            name: text("name").context("a column without a name")?,
            kind,
            written,
            nullable: column["nullable"].as_bool().unwrap_or(true),
            origin: text("origin").unwrap_or_default(),
            key: column["key"].as_u64().unwrap_or_default(),
            parent: parent
                .rsplit_once('.')
                .map(|(table, column)| (table.to_owned(), column.to_owned())),
            choices,
        };
        if let Some(table) = tables.last_mut() {
            table.columns.push(column);
        }
    }
    Ok(tables)
}

/// `enum('small','it''s')`
fn choices_of_mysql(written: &str) -> Vec<String> {
    let inner = written
        .split_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .unwrap_or_default();
    let mut choices = Vec::new();
    let mut characters = inner.chars().peekable();
    while characters.next().is_some_and(|character| character == '\'') {
        let mut choice = String::new();
        while let Some(character) = characters.next() {
            if character != '\'' {
                choice.push(character);
            } else if characters.next_if_eq(&'\'').is_some() {
                choice.push('\'');
            } else {
                break;
            }
        }
        choices.push(choice);
        characters.next_if_eq(&',');
    }
    choices
}

/// `Customer ID`, `customerId` and `CUSTOMER_ID` become `customer_id`.
fn snake(name: &str) -> String {
    let characters = name.chars().collect::<Vec<_>>();
    let mut snake = String::new();
    for (index, character) in characters.iter().enumerate() {
        if !character.is_ascii_alphanumeric() {
            if !snake.is_empty() && !snake.ends_with('_') {
                snake.push('_');
            }
            continue;
        }
        let before = index.checked_sub(1).map(|index| characters[index]);
        let starts_word = character.is_ascii_uppercase()
            && before.is_some_and(|before| {
                before.is_ascii_lowercase()
                    || before.is_ascii_digit()
                    || (before.is_ascii_uppercase()
                        && characters
                            .get(index + 1)
                            .is_some_and(char::is_ascii_lowercase))
            });
        if starts_word && !snake.ends_with('_') {
            snake.push('_');
        }
        snake.push(character.to_ascii_lowercase());
    }
    let snake = snake.trim_end_matches('_');
    if snake.starts_with(|first: char| first.is_ascii_lowercase()) {
        snake.to_owned()
    } else {
        format!("n{snake}")
    }
}

/// Names that the code needs for something else.
const TAKEN: &[&str] = &[
    "Option",
    "Some",
    "None",
    "Vec",
    "String",
    "Result",
    "Ok",
    "Err",
    "Box",
    "Self",
    "Send",
    "Sync",
    "Copy",
    "Clone",
    "Debug",
    "Default",
    "Entity",
    "Row",
    "Crud",
    "Page",
    "Slice",
    "Json",
    "Value",
    "Serialize",
    "Deserialize",
    "DateTime",
    "Utc",
    "Uuid",
    "Decimal",
    "Arc",
    "DataError",
];

fn names(tables: &[Table]) -> BTreeMap<String, Names> {
    let mut used = BTreeSet::from(["choices".to_owned(), "main".to_owned(), "lib".to_owned()]);
    let mut types = TAKEN
        .iter()
        .map(|&name| name.to_owned())
        .collect::<BTreeSet<_>>();
    let free = |used: &mut BTreeSet<String>, wanted: String, ending: &str| {
        let mut name = wanted;
        while !used.insert(name.clone()) {
            name.push_str(ending);
        }
        name
    };
    tables
        .iter()
        .map(|table| {
            let many = snake(&table.name);
            let one = singular(&many);
            let mut module = one.clone();
            if KEYWORDS.contains(&module.as_str()) {
                module.push_str("_table");
            }
            let names = Names {
                module: free(&mut used, module, "_table"),
                entity: free(&mut types, pascal(&one), "Row"),
                repository: free(&mut types, pascal(&many), "Repository"),
            };
            (table.name.clone(), names)
        })
        .collect()
}

impl Table {
    /// The only column of the primary key.
    fn id(&self) -> Option<&Column> {
        let mut keys = self.columns.iter().filter(|column| column.key > 0);
        let first = keys.next()?;
        keys.next().is_none().then_some(first)
    }

    fn has_json(&self) -> bool {
        let is_json = |column: &Column| matches!(column.kind.as_str(), "json" | "jsonb");
        self.columns.iter().any(is_json)
    }
}

struct Source<'a> {
    dialect: &'a str,
    tables: &'a [Table],
    chosen: &'a [&'a Table],
    names: &'a BTreeMap<String, Names>,
}

impl Source<'_> {
    fn table(
        &self,
        table: &Table,
        enums: &mut BTreeMap<String, String>,
    ) -> Result<(String, BTreeSet<&'static str>)> {
        let names = &self.names[&table.name];
        let id = table.id();
        let mut features = BTreeSet::new();
        let mut uses = BTreeSet::new();
        let mut fields = String::new();
        let mut used = BTreeSet::new();
        for column in &table.columns {
            if column.origin == "generated" {
                fields.push_str(&format!(
                    "    // The database computes `{}`. Read it with a query.\n",
                    column.name
                ));
                continue;
            }
            let field = self.field(table, column, enums, &mut uses)?;
            features.extend(field.feature);
            let mut options = Vec::new();
            let mut name = snake(&column.name);
            while !used.insert(name.clone()) {
                name.push('_');
            }
            if matches!(name.as_str(), "self" | "super" | "crate") {
                name.push('_');
            }
            if name != column.name {
                options.push(format!("name = {:?}", column.name));
            }
            options.extend(field.attribute);
            if !options.is_empty() {
                fields.push_str(&format!("    #[column({})]\n", options.join(", ")));
            }
            let is_time = field.rust == "DateTime<Utc>" && column.origin == "default";
            if id.is_some_and(|id| id.name == column.name) {
                let chosen_by_database = matches!(column.origin.as_str(), "auto" | "default")
                    && !(self.dialect == "MySql" && column.origin == "default");
                fields.push_str(if chosen_by_database {
                    "    #[id]\n"
                } else {
                    "    #[id(assigned)]\n"
                });
            } else if id.is_some() && is_time && name == "created_at" {
                fields.push_str("    #[created_at]\n");
            } else if id.is_some() && is_time && name == "updated_at" {
                fields.push_str("    #[updated_at]\n");
            } else if let (true, Some(parent)) = (id.is_some(), self.parent(table, column)) {
                let parent = &self.names[&parent.name];
                fields.push_str(&format!("    #[belongs_to({})]\n", parent.entity));
                if parent.entity != names.entity {
                    uses.insert(format!("crate::{}::{}", parent.module, parent.entity));
                }
            }
            if KEYWORDS.contains(&name.as_str()) {
                name.insert_str(0, "r#");
            }
            let rust = if column.nullable {
                format!("Option<{}>", field.rust)
            } else {
                field.rust
            };
            fields.push_str(&format!("    pub {name}: {rust},\n"));
        }
        if used.is_empty() {
            bail!("the table `{}` has no columns that can be read", table.name);
        }
        let uses = imports(&fields, uses);
        let text = match id {
            Some(id) => {
                let id = self.field(table, id, enums, &mut BTreeSet::new())?.rust;
                format!(
                    "{uses}\n{UNUSED}\n#[derive(Debug, Clone, Serialize, Deserialize, Entity)]\n\
                     #[entity(table = {:?}, unchecked)]\npub struct {} {{\n{fields}}}\n\n\
                     /// `Crud` gives insert, find, get, update, delete, list and count. Add your own\n\
                     /// queries with `#[query(\"select ...\")]`.\n\
                     #[repository]\n{UNUSED}\npub trait {}: Crud<{}, {id}> {{}}\n",
                    table.name, names.entity, names.repository, names.entity
                )
            }
            None => format!(
                "{uses}\n/// `{table}` has no primary key of one column, so there is no `Crud` for it.\n\
                 /// Read and change it with queries.\n\
                 {UNUSED}\n#[derive(Debug, Clone, Serialize, Deserialize, Row)]\n\
                 pub struct {entity} {{\n{fields}}}\n\n\
                 #[repository]\n{UNUSED}\npub trait {repository} {{\n    \
                 #[query({query:?})]\n    \
                 async fn some(&self, limit: i64, offset: i64) -> Result<Vec<{entity}>, DataError>;\n}}\n",
                table = table.name,
                entity = names.entity,
                repository = names.repository,
                query = self.select(table),
            ),
        };
        Ok((text, features))
    }

    fn select(&self, table: &Table) -> String {
        let quote = |name: &str| {
            if self.dialect == "MySql" {
                format!("`{name}`")
            } else {
                format!("\"{name}\"")
            }
        };
        let columns = table
            .columns
            .iter()
            .filter(|column| column.origin != "generated")
            .map(|column| {
                let name = quote(&column.name);
                match simple(self.dialect, column) {
                    None if self.dialect == "Postgres" => format!("{name}::text as {name}"),
                    _ => name,
                }
            })
            .collect::<Vec<_>>();
        let order = table
            .columns
            .iter()
            .filter(|column| column.key > 0)
            .map(|column| quote(&column.name))
            .collect::<Vec<_>>();
        let order = if order.is_empty() {
            "1".to_owned()
        } else {
            order.join(", ")
        };
        format!(
            "select {} from {} order by {order} limit :limit offset :offset",
            columns.join(", "),
            quote(&table.name),
        )
    }

    /// The table of a column that refers to the id of another one, when both
    /// have the same type.
    fn parent(&self, table: &Table, column: &Column) -> Option<&Table> {
        let (parent, key) = column.parent.as_ref()?;
        let is_there = self.chosen.iter().any(|table| table.name == *parent);
        let parent = self.tables.iter().find(|table| table.name == *parent)?;
        let id = parent.id()?;
        // Two columns that refer to the same table would be one relation.
        let same = |other: &&Column| {
            other
                .parent
                .as_ref()
                .is_some_and(|(name, _)| *name == parent.name)
        };
        let is_only = table.columns.iter().filter(same).count() == 1;
        let types = simple(self.dialect, id)?.0 == simple(self.dialect, column)?.0;
        (is_there && is_only && types && id.name == *key && !column.nullable).then_some(parent)
    }

    fn field(
        &self,
        table: &Table,
        column: &Column,
        enums: &mut BTreeMap<String, String>,
        uses: &mut BTreeSet<String>,
    ) -> Result<Field> {
        if !column.choices.is_empty() {
            // A type of PostgreSQL has a name, and other tables use it too.
            let name = if self.dialect == "Postgres" {
                pascal(&snake(&column.kind))
            } else {
                pascal(&singular(&snake(&table.name))) + &pascal(&snake(&column.name))
            };
            let name = if TAKEN.contains(&name.as_str())
                || self
                    .names
                    .values()
                    .any(|names| names.entity == name || names.repository == name)
            {
                format!("{name}Choice")
            } else {
                name
            };
            enums.insert(name.clone(), choices(&name, &column.choices));
            uses.insert(format!("crate::choices::{name}"));
            let text = (self.dialect == "Postgres").then(|| format!("text = {:?}", column.written));
            return Ok(Field {
                rust: name,
                attribute: text,
                feature: None,
            });
        }
        if let Some((rust, feature)) = simple(self.dialect, column) {
            let is_json = rust == "Value";
            return Ok(Field {
                rust,
                attribute: is_json.then(|| "json".to_owned()),
                feature,
            });
        }
        if self.dialect == "Postgres" {
            // Every type of PostgreSQL can be written as text.
            return Ok(Field {
                rust: "String".to_owned(),
                attribute: Some(format!("text = {:?}", column.written)),
                feature: None,
            });
        }
        bail!(
            "the column `{}.{}` has the type `{}`, which Scafra does not read; \
             name the other tables: scafra db import <table> ...",
            table.name,
            column.name,
            column.written
        )
    }
}

fn choices(name: &str, values: &[String]) -> String {
    let mut used = BTreeSet::new();
    let variants = values
        .iter()
        .map(|value| {
            let mut variant = pascal(&snake(value));
            while matches!(variant.as_str(), "Self") || !used.insert(variant.clone()) {
                variant.push('_');
            }
            if variant == *value {
                format!("    {variant},\n")
            } else {
                format!("    #[serde(rename = {value:?})]\n    {variant},\n")
            }
        })
        .collect::<String>();
    format!(
        "{UNUSED}\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, DbEnum)]\n\
         pub enum {name} {{\n{variants}}}\n"
    )
}

/// The type in Rust, and the feature of Scafra that has it.
fn simple(dialect: &str, column: &Column) -> Option<(String, Option<&'static str>)> {
    if !column.choices.is_empty() {
        return None;
    }
    match dialect {
        "Postgres" => match column.kind.strip_prefix('_') {
            Some(item) => {
                let (item, feature) = postgres(item)?;
                (item != "Value").then(|| (format!("Vec<{item}>"), feature))
            }
            None => postgres(&column.kind).map(owned),
        },
        "MySql" => mysql(column).map(owned),
        _ => Some(owned(sqlite(&column.kind))),
    }
}

fn owned((rust, feature): Known) -> (String, Option<&'static str>) {
    (rust.to_owned(), feature)
}

type Known = (&'static str, Option<&'static str>);

const CHRONO: Option<&str> = Some("chrono");

fn postgres(kind: &str) -> Option<Known> {
    Some(match kind {
        "bool" => ("bool", None),
        "int2" => ("i16", None),
        "int4" => ("i32", None),
        "int8" => ("i64", None),
        "float4" => ("f32", None),
        "float8" => ("f64", None),
        "numeric" => ("Decimal", Some("decimal")),
        "text" | "varchar" | "bpchar" | "name" => ("String", None),
        "bytea" => ("Vec<u8>", None),
        "uuid" => ("Uuid", Some("uuid")),
        "timestamptz" => ("DateTime<Utc>", CHRONO),
        "timestamp" => ("NaiveDateTime", CHRONO),
        "date" => ("NaiveDate", CHRONO),
        "time" => ("NaiveTime", CHRONO),
        "json" | "jsonb" => ("Value", None),
        _ => return None,
    })
}

fn mysql(column: &Column) -> Option<Known> {
    let written = column.written.to_ascii_lowercase();
    let unsigned = written.contains("unsigned");
    Some(match column.kind.to_ascii_lowercase().as_str() {
        "tinyint" if written.starts_with("tinyint(1)") => ("bool", None),
        "tinyint" if unsigned => ("u8", None),
        "tinyint" => ("i8", None),
        "smallint" | "year" if unsigned || written.starts_with("year") => ("u16", None),
        "smallint" => ("i16", None),
        "mediumint" | "int" if unsigned => ("u32", None),
        "mediumint" | "int" => ("i32", None),
        "bigint" if unsigned => ("u64", None),
        "bigint" => ("i64", None),
        "float" => ("f32", None),
        "double" => ("f64", None),
        "decimal" => ("Decimal", Some("decimal")),
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "set" => {
            ("String", None)
        }
        "binary" if written == "binary(16)" => ("Uuid", Some("uuid")),
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
            ("Vec<u8>", None)
        }
        "timestamp" | "datetime" => ("DateTime<Utc>", CHRONO),
        "date" => ("NaiveDate", CHRONO),
        "time" => ("NaiveTime", CHRONO),
        "json" => ("Value", None),
        _ => return None,
    })
}

/// SQLite keeps whatever it gets, so the type is what the author meant.
fn sqlite(kind: &str) -> Known {
    let has = |part: &str| kind.contains(part);
    if has("bool") {
        ("bool", None)
    } else if has("int") {
        ("i64", None)
    } else if has("datetime") || has("timestamp") {
        ("DateTime<Utc>", CHRONO)
    } else if kind == "date" {
        ("NaiveDate", CHRONO)
    } else if ["real", "doub", "floa", "numeric", "decimal"]
        .iter()
        .any(|part| has(part))
    {
        ("f64", None)
    } else if has("blob") || kind.is_empty() {
        ("Vec<u8>", None)
    } else {
        ("String", None)
    }
}

fn imports(fields: &str, mut uses: BTreeSet<String>) -> String {
    let has = |name: &str| {
        fields
            .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .any(|word| word == name)
    };
    let chrono = ["DateTime", "NaiveDate", "NaiveDateTime", "NaiveTime", "Utc"]
        .into_iter()
        .filter(|name| has(name))
        .collect::<Vec<_>>();
    if !chrono.is_empty() {
        uses.insert(format!("scafra::data::chrono::{{{}}}", chrono.join(", ")));
    }
    if has("Uuid") {
        uses.insert("scafra::data::uuid::Uuid".to_owned());
    }
    if has("Decimal") {
        uses.insert("scafra::data::Decimal".to_owned());
    }
    if has("Value") {
        uses.insert("serde_json::Value".to_owned());
    }
    uses.insert("scafra::prelude::*".to_owned());
    uses.insert("serde::{Deserialize, Serialize}".to_owned());
    uses.iter().map(|path| format!("use {path};\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_other_systems_become_names_in_rust() {
        for (given, expected) in [
            ("customerId", "customer_id"),
            ("CUSTOMER_ID", "customer_id"),
            ("CustomerID", "customer_id"),
            ("Order Details", "order_details"),
            ("HTTPStatus", "http_status"),
            ("2fa", "n2fa"),
        ] {
            assert_eq!(snake(given), expected);
        }
    }

    #[test]
    fn values_of_an_enum_in_mysql() {
        assert_eq!(
            choices_of_mysql("enum('small','it''s, big','')"),
            ["small", "it's, big", ""]
        );
        assert!(choices_of_mysql("enum").is_empty());
    }

    #[test]
    fn two_tables_never_have_the_same_name() {
        let table = |name: &str| Table {
            name: name.to_owned(),
            columns: Vec::new(),
        };
        let names = names(&[
            table("order"),
            table("orders"),
            table("options"),
            table("type"),
        ]);
        let modules = names.values().map(|names| names.module.as_str());
        assert_eq!(
            modules.collect::<Vec<_>>(),
            ["option", "order", "order_table", "type_table"]
        );
        let types = names
            .values()
            .flat_map(|names| [&names.entity, &names.repository])
            .collect::<BTreeSet<_>>();
        assert_eq!(types.len(), 8);
        assert!(!types.contains(&"Option".to_owned()));
    }
}
