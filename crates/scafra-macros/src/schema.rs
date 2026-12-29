//! Checks SQL against the tables that the migrations make, while compiling and
//! without a database.
//!
//! The check knows names, not types. Where it cannot be sure, for example with
//! a table made by a statement that it cannot read, it accepts the query: a
//! correct query must never be rejected for something that is missing here.

use std::{collections::BTreeMap, path::Path};

use sqlparser::{
    ast::{
        AlterTableOperation, Assignment, AssignmentTarget, ColumnDef, ColumnOption, DataType, Expr,
        FromTable, Ident, ObjectName, ObjectType, OnConflictAction, OnInsert, Query,
        RenameTableNameKind, SelectItem, SelectItemQualifiedWildcardKind, SetExpr, Statement,
        TableAlias, TableFactor, TableObject, TableWithJoins, UpdateTableFromKind,
    },
    dialect::{Dialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect},
    parser::Parser,
    tokenizer::{Token, Tokenizer},
};

/// The columns of a table. `None` when they are not known.
type Columns = Option<Vec<String>>;

/// The tables after every migration has run, by name in lowercase.
#[derive(Debug, Default)]
pub(crate) struct Schema {
    tables: BTreeMap<String, Columns>,
    /// The columns, by table, that nothing in the migrations fills when an
    /// insert leaves them out: no default, no identity, no type of integers and
    /// no trigger. A table is only here when all that made it could be read.
    unfilled: BTreeMap<String, Vec<String>>,
}

/// One table, alias or subquery that a statement reads from.
#[derive(Debug, Clone)]
struct Relation {
    name: String,
    columns: Columns,
}

fn dialects() -> [&'static dyn Dialect; 3] {
    [&PostgreSqlDialect {}, &SQLiteDialect {}, &MySqlDialect {}]
}

/// Words without a table that are not columns of it.
const ALWAYS_THERE: &[&str] = &[
    "current_date",
    "current_time",
    "current_timestamp",
    "current_user",
    "localtime",
    "localtimestamp",
    "session_user",
    "default",
    "rowid",
    "oid",
    "ctid",
    "xmin",
    "xmax",
    "tableoid",
];

impl Schema {
    /// `None` when there are no migrations to compare with.
    pub(crate) fn read(files: &[(i64, String, String)]) -> std::io::Result<Option<Self>> {
        let mut schema = Self::default();
        for (_, _, path) in files {
            schema.apply(&std::fs::read_to_string(Path::new(path))?);
        }
        Ok((!files.is_empty()).then_some(schema))
    }

    fn apply(&mut self, sql: &str) {
        // The dialect that can read most of the file is the one it is for.
        let Some(statements) = dialects()
            .into_iter()
            .map(|dialect| statements(dialect, sql))
            .min_by_key(|statements| statements.iter().filter(|(read, _)| read.is_none()).count())
        else {
            return;
        };
        for (statement, text) in statements {
            self.forget_triggered(&text);
            match statement {
                Some(statement) => self.change(&statement),
                None => self.forget(&text),
            }
        }
    }

    fn change(&mut self, statement: &Statement) {
        match statement {
            Statement::CreateTable(table) => {
                let columns = if table.query.is_some()
                    || table.like.is_some()
                    || table.clone.is_some()
                    || table.columns.is_empty()
                {
                    None
                } else {
                    Some(
                        table
                            .columns
                            .iter()
                            .map(|column| named(&column.name))
                            .collect(),
                    )
                };
                let key = table_key(&table.name);
                if columns.is_some() {
                    let unfilled = table
                        .columns
                        .iter()
                        .filter(|column| !may_be_filled(column))
                        .map(|column| named(&column.name))
                        .collect();
                    self.unfilled.insert(key.clone(), unfilled);
                } else {
                    self.unfilled.remove(&key);
                }
                self.tables.insert(key, columns);
            }
            Statement::CreateView(view) => {
                let columns = if view.columns.is_empty() {
                    self.output_of(&view.query, &[])
                } else {
                    Some(
                        view.columns
                            .iter()
                            .map(|column| named(&column.name))
                            .collect(),
                    )
                };
                self.unfilled.remove(&table_key(&view.name));
                self.tables.insert(table_key(&view.name), columns);
            }
            Statement::Drop {
                object_type: ObjectType::Table | ObjectType::View | ObjectType::MaterializedView,
                names,
                ..
            } => {
                for name in names {
                    self.tables.remove(&table_key(name));
                    self.unfilled.remove(&table_key(name));
                }
            }
            Statement::AlterTable(table) => {
                let mut key = table_key(&table.name);
                for operation in &table.operations {
                    if let AlterTableOperation::RenameTable {
                        table_name: RenameTableNameKind::To(name) | RenameTableNameKind::As(name),
                    } = operation
                    {
                        let columns = self.tables.remove(&key).unwrap_or_default();
                        let unfilled = self.unfilled.remove(&key);
                        key = table_key(name);
                        self.tables.insert(key.clone(), columns);
                        if let Some(unfilled) = unfilled {
                            self.unfilled.insert(key.clone(), unfilled);
                        }
                        continue;
                    }
                    if let Some(Some(columns)) = self.tables.get_mut(&key) {
                        alter(columns, operation);
                    }
                    match operation {
                        AlterTableOperation::AddColumn { column_def, .. } => {
                            if let Some(unfilled) = self.unfilled.get_mut(&key) {
                                if !may_be_filled(column_def) {
                                    unfilled.push(named(&column_def.name));
                                }
                            }
                        }
                        // A default can be added, a column renamed or changed:
                        // the table is no longer certain.
                        _ => {
                            self.unfilled.remove(&key);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The tables named in a statement that could not be read are uncertain.
    fn forget(&mut self, text: &str) {
        let words = text
            .split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if !matches!(words.first().map(String::as_str), Some("create" | "alter")) {
            return;
        }
        let position = words
            .iter()
            .position(|word| word == "table" || word == "view");
        let named = position.and_then(|position| {
            words[position + 1..]
                .iter()
                .take(5)
                .find(|word| !["if", "not", "exists", "only", "public"].contains(&word.as_str()))
        });
        if let Some(name) = named {
            self.tables.insert(name.clone(), None);
            self.unfilled.remove(name);
        }
    }

    /// A trigger can fill any column of the tables that it names.
    fn forget_triggered(&mut self, text: &str) {
        let words = text
            .split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if words.iter().any(|word| word == "trigger") {
            for word in &words {
                self.unfilled.remove(word);
            }
        }
    }

    /// The migrations make the column, and nothing fills it when an insert
    /// leaves it out. `false` when that is not certain.
    pub(crate) fn is_unfilled(&self, table: &str, column: &str) -> bool {
        let name = table.rsplit('.').next().unwrap_or(table);
        self.unfilled
            .get(&name.to_lowercase())
            .is_some_and(|unfilled| contains(unfilled, column))
    }

    /// Checks the table and the columns of an entity.
    pub(crate) fn check_table<'a>(
        &self,
        table: &str,
        columns: impl Iterator<Item = &'a str>,
    ) -> Result<(), String> {
        let name = table.rsplit('.').next().unwrap_or(table);
        let Some(known) = self.tables.get(&name.to_lowercase()) else {
            return Err(self.unknown_table(name));
        };
        let Some(known) = known else { return Ok(()) };
        for column in columns {
            if !contains(known, column) {
                return Err(unknown_column(&format!("table `{name}`"), column, known));
            }
        }
        Ok(())
    }

    fn unknown_table(&self, name: &str) -> String {
        let hint = closest(name, self.tables.keys().map(String::as_str));
        scafra_build::with_code(
            "SCF0304",
            format!("the migrations make no table `{name}`{hint}"),
        )
    }

    /// Checks a query and returns the names of the columns in its answer.
    pub(crate) fn check_query(&self, numbered: &str, positional: &str) -> Result<Columns, String> {
        let [postgres, sqlite, mysql] = dialects();
        let mut problem = None;
        for (dialect, sql) in [
            (postgres, numbered),
            (sqlite, numbered),
            (mysql, positional),
        ] {
            match Parser::parse_sql(dialect, sql) {
                Ok(statements) => {
                    let mut output = None;
                    for statement in &statements {
                        output = self.check_statement(statement)?;
                    }
                    return Ok(output);
                }
                Err(error) => problem = problem.or(Some(error)),
            }
        }
        let problem = problem
            .map(|problem| problem.to_string())
            .unwrap_or_default();
        Err(scafra_build::with_code(
            "SCF0303",
            format!(
            "this SQL cannot be read: {}\nIf it is correct, write `#[query(unchecked, \"...\")]`",
            problem.trim_start_matches("sql parser error: ")
        ),
        ))
    }

    fn check_statement(&self, statement: &Statement) -> Result<Columns, String> {
        let mut check = Check {
            schema: self,
            scopes: vec![self.scope_of(statement)?],
        };
        check.targets(statement)?;
        crate::walk::statement(&mut check, statement)?;
        let relations = check
            .scopes
            .first()
            .map_or(&[][..], |scope| &scope.relations);
        Ok(match statement {
            Statement::Query(query) => self.output_of(query, &[]),
            Statement::Insert(insert) => insert
                .returning
                .as_ref()
                .and_then(|items| projection(items, relations)),
            Statement::Update(update) => update
                .returning
                .as_ref()
                .and_then(|items| projection(items, relations)),
            Statement::Delete(delete) => delete
                .returning
                .as_ref()
                .and_then(|items| projection(items, relations)),
            _ => None,
        })
    }

    /// What `insert`, `update` and `delete` can name outside a subquery.
    fn scope_of(&self, statement: &Statement) -> Result<Scope, String> {
        let mut scope = Scope::default();
        match statement {
            Statement::Insert(insert) => {
                if let TableObject::TableName(name) = &insert.table {
                    let columns = self.columns_of(name)?;
                    scope.add(&last(name), columns.clone());
                    scope.add("excluded", columns.clone());
                    if let Some(alias) = &insert.table_alias {
                        scope.add(&named(&alias.alias), columns);
                    }
                } else {
                    scope.open();
                }
            }
            Statement::Update(update) => {
                self.add_table(&mut scope, &update.table, &[])?;
                if let Some(
                    UpdateTableFromKind::BeforeSet(tables) | UpdateTableFromKind::AfterSet(tables),
                ) = &update.from
                {
                    for table in tables {
                        self.add_table(&mut scope, table, &[])?;
                    }
                }
            }
            Statement::Delete(delete) => {
                let (FromTable::WithFromKeyword(tables) | FromTable::WithoutKeyword(tables)) =
                    &delete.from;
                for table in tables.iter().chain(delete.using.iter().flatten()) {
                    self.add_table(&mut scope, table, &[])?;
                }
            }
            _ => {}
        }
        Ok(scope)
    }

    fn columns_of(&self, name: &ObjectName) -> Result<Columns, String> {
        // Tables of the database itself, such as `information_schema.tables`.
        let schema = (name.0.len() > 1)
            .then(|| name.0.first().and_then(|part| part.as_ident()).map(named))
            .flatten()
            .unwrap_or_default()
            .to_lowercase();
        if ["information_schema", "pg_catalog"].contains(&schema.as_str())
            || last(name).starts_with("pg_")
            || last(name).starts_with("sqlite_")
        {
            return Ok(None);
        }
        self.tables
            .get(&table_key(name))
            .cloned()
            .ok_or_else(|| self.unknown_table(&last(name)))
    }

    /// The names that can be used inside one query, without those around it.
    fn scope_of_query(&self, query: &Query, outer: &[Relation]) -> Result<Scope, String> {
        let mut scope = Scope::default();
        let mut tables = outer.to_vec();
        if let Some(with) = &query.with {
            for table in &with.cte_tables {
                let name = named(&table.alias.name);
                let columns = if with.recursive && table.alias.columns.is_empty() {
                    // The body can name itself, so its first part decides.
                    let first = match table.query.body.as_ref() {
                        SetExpr::SetOperation { left, .. } => left,
                        body => body,
                    };
                    self.output_of_body(first, &tables)
                } else {
                    renamed(self.output_of(&table.query, &tables), &table.alias)
                };
                tables.push(Relation { name, columns });
            }
        }
        scope.tables = tables;
        self.add_body(&mut scope, &query.body)?;
        Ok(scope)
    }

    fn add_body(&self, scope: &mut Scope, body: &SetExpr) -> Result<(), String> {
        match body {
            SetExpr::Select(select) => {
                let tables = scope.tables.clone();
                for table in &select.from {
                    self.add_table(scope, table, &tables)?;
                }
                for item in &select.projection {
                    match item {
                        SelectItem::ExprWithAlias { alias, .. } => {
                            scope.aliases.push(named(alias));
                        }
                        SelectItem::ExprWithAliases { aliases, .. } => {
                            scope.aliases.extend(aliases.iter().map(named));
                        }
                        _ => {}
                    }
                }
            }
            SetExpr::SetOperation { left, right, .. } => {
                self.add_body(scope, left)?;
                self.add_body(scope, right)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn add_table(
        &self,
        scope: &mut Scope,
        table: &TableWithJoins,
        tables: &[Relation],
    ) -> Result<(), String> {
        self.add_factor(scope, &table.relation, tables)?;
        for join in &table.joins {
            self.add_factor(scope, &join.relation, tables)?;
        }
        Ok(())
    }

    fn add_factor(
        &self,
        scope: &mut Scope,
        factor: &TableFactor,
        tables: &[Relation],
    ) -> Result<(), String> {
        match factor {
            TableFactor::Table {
                name, alias, args, ..
            } => {
                let own = (name.0.len() == 1)
                    .then(|| {
                        tables
                            .iter()
                            .rev()
                            .find(|table| table.name.eq_ignore_ascii_case(&last(name)))
                    })
                    .flatten();
                let columns = if args.is_some() {
                    // A function such as `unnest(...)`.
                    None
                } else if let Some(own) = own {
                    own.columns.clone()
                } else {
                    self.columns_of(name)?
                };
                let shown = alias
                    .as_ref()
                    .map_or_else(|| last(name), |alias| named(&alias.name));
                let columns = match alias {
                    Some(alias) => renamed(columns, alias),
                    None => columns,
                };
                scope.add(&shown, columns);
            }
            TableFactor::Derived {
                subquery, alias, ..
            } => {
                let columns = self.output_of(subquery, tables);
                if let Some(alias) = alias {
                    scope.add(&named(&alias.name), renamed(columns, alias));
                } else {
                    scope.add("", columns);
                }
            }
            TableFactor::NestedJoin {
                table_with_joins,
                alias,
            } => {
                self.add_table(scope, table_with_joins, tables)?;
                if alias.is_some() {
                    scope.open();
                }
            }
            _ => scope.open(),
        }
        Ok(())
    }

    fn output_of(&self, query: &Query, outer: &[Relation]) -> Columns {
        let scope = self.scope_of_query(query, outer).ok()?;
        self.output_of_body(&query.body, &scope.tables)
    }

    fn output_of_body(&self, body: &SetExpr, tables: &[Relation]) -> Columns {
        match body {
            SetExpr::Select(select) => {
                let mut scope = Scope::default();
                for table in &select.from {
                    self.add_table(&mut scope, table, tables).ok()?;
                }
                projection(&select.projection, &scope.relations)
            }
            SetExpr::Query(query) => self.output_of(query, tables),
            SetExpr::SetOperation { left, .. } => self.output_of_body(left, tables),
            _ => None,
        }
    }
}

fn alter(columns: &mut Vec<String>, operation: &AlterTableOperation) {
    match operation {
        AlterTableOperation::AddColumn { column_def, .. } => {
            let name = named(&column_def.name);
            if !contains(columns, &name) {
                columns.push(name);
            }
        }
        AlterTableOperation::DropColumn { column_names, .. } => {
            columns.retain(|column| {
                !column_names
                    .iter()
                    .any(|dropped| named(dropped).eq_ignore_ascii_case(column))
            });
        }
        AlterTableOperation::RenameColumn {
            old_column_name: old,
            new_column_name: new,
        }
        | AlterTableOperation::ChangeColumn {
            old_name: old,
            new_name: new,
            ..
        } => {
            for column in columns {
                if column.eq_ignore_ascii_case(&named(old)) {
                    *column = named(new);
                }
            }
        }
        _ => {}
    }
}

/// The database may give the column a value of its own: a default, an
/// identity, `AUTOINCREMENT`, a key of integers that SQLite fills with the
/// `rowid`, or a type of its own, such as a domain with a default. Only the
/// options listed here are known to fill nothing.
fn may_be_filled(column: &ColumnDef) -> bool {
    let integers = column.data_type.to_string().to_lowercase();
    if integers.contains("int") || integers.contains("serial") {
        return true;
    }
    if matches!(column.data_type, DataType::Custom(..)) {
        return true;
    }
    !column.options.iter().all(|option| {
        matches!(
            option.option,
            ColumnOption::Null
                | ColumnOption::NotNull
                | ColumnOption::PrimaryKey(_)
                | ColumnOption::Unique(_)
                | ColumnOption::ForeignKey(_)
                | ColumnOption::Check(_)
                | ColumnOption::CharacterSet(_)
                | ColumnOption::Collation(_)
                | ColumnOption::Comment(_)
        )
    })
}

/// Each statement of a file, with its text when it cannot be read.
fn statements(dialect: &dyn Dialect, sql: &str) -> Vec<(Option<Statement>, String)> {
    let Ok(tokens) = Tokenizer::new(dialect, sql).tokenize() else {
        return sql.split(';').map(|part| (None, part.to_owned())).collect();
    };
    tokens
        .split(|token| *token == Token::SemiColon)
        .filter(|tokens| {
            tokens
                .iter()
                .any(|token| !matches!(token, Token::Whitespace(_)))
        })
        .map(|tokens| {
            let mut parser = Parser::new(dialect).with_tokens(tokens.to_vec());
            let statement = parser
                .parse_statement()
                .ok()
                .filter(|_| parser.peek_token().token == Token::EOF);
            let text = tokens.iter().map(ToString::to_string).collect::<String>();
            (statement, text)
        })
        .collect()
}

/// PostgreSQL turns names without quotes into lowercase. The other databases
/// keep them, and compare without looking at the case.
fn named(name: &Ident) -> String {
    name.value.clone()
}

fn last(name: &ObjectName) -> String {
    name.0
        .last()
        .and_then(|part| part.as_ident())
        .map(named)
        .unwrap_or_default()
}

fn table_key(name: &ObjectName) -> String {
    last(name).to_lowercase()
}

fn contains(columns: &[String], name: &str) -> bool {
    columns
        .iter()
        .any(|column| column.eq_ignore_ascii_case(name))
}

fn renamed(columns: Columns, alias: &TableAlias) -> Columns {
    if alias.columns.is_empty() {
        return columns;
    }
    let mut names = alias
        .columns
        .iter()
        .map(|column| named(&column.name))
        .collect::<Vec<_>>();
    if let Some(columns) = columns {
        names.extend(columns.into_iter().skip(names.len()));
    }
    Some(names)
}

/// The names of the columns in an answer, or `None` when one is not known.
fn projection(items: &[SelectItem], relations: &[Relation]) -> Columns {
    let mut names = Vec::new();
    for item in items {
        match item {
            SelectItem::ExprWithAlias { alias, .. } => names.push(named(alias)),
            SelectItem::ExprWithAliases { aliases, .. } => {
                names.extend(aliases.iter().map(named));
            }
            SelectItem::UnnamedExpr(expression) => names.push(name_of(expression)),
            SelectItem::Wildcard(_) => {
                for relation in relations {
                    names.extend(relation.columns.clone()?);
                }
            }
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(name), _) => {
                let relation = relations
                    .iter()
                    .find(|relation| relation.name.eq_ignore_ascii_case(&last(name)))?;
                names.extend(relation.columns.clone()?);
            }
            SelectItem::QualifiedWildcard(..) => return None,
        }
    }
    Some(names)
}

/// The name that the database gives an expression without one.
fn name_of(expression: &Expr) -> String {
    match expression {
        Expr::Identifier(name) => named(name),
        Expr::CompoundIdentifier(names) => names.last().map(named).unwrap_or_default(),
        Expr::Function(function) => last(&function.name),
        Expr::Cast { expr, .. } | Expr::Nested(expr) => name_of(expr),
        _ => String::from("?column?"),
    }
}

#[derive(Debug, Default)]
struct Scope {
    relations: Vec<Relation>,
    /// Names from `with`.
    tables: Vec<Relation>,
    /// Names given in the `select` list, which `order by` can use.
    aliases: Vec<String>,
}

impl Scope {
    fn add(&mut self, name: &str, columns: Columns) {
        self.relations.push(Relation {
            name: name.to_owned(),
            columns,
        });
    }

    fn open(&mut self) {
        self.add("", None);
    }
}

struct Check<'a> {
    schema: &'a Schema,
    /// The innermost query last.
    scopes: Vec<Scope>,
}

impl Check<'_> {
    /// The columns that a statement writes to.
    fn targets(&self, statement: &Statement) -> Result<(), String> {
        let (target, names, assignments): (_, &[ObjectName], Vec<&Assignment>) = match statement {
            Statement::Insert(insert) => {
                let on_conflict = match &insert.on {
                    Some(OnInsert::DuplicateKeyUpdate(assignments)) => &assignments[..],
                    Some(OnInsert::OnConflict(conflict)) => match &conflict.action {
                        OnConflictAction::DoUpdate(update) => &update.assignments[..],
                        OnConflictAction::DoNothing => &[],
                    },
                    _ => &[],
                };
                let assignments = insert.assignments.iter().chain(on_conflict).collect();
                (0, &insert.columns, assignments)
            }
            Statement::Update(update) => (0, &[], update.assignments.iter().collect()),
            _ => return Ok(()),
        };
        let assigned = assignments
            .iter()
            .flat_map(|assignment| match &assignment.target {
                AssignmentTarget::ColumnName(name) => std::slice::from_ref(name),
                AssignmentTarget::Tuple(names) => names,
            });
        let Some(Relation {
            name,
            columns: Some(columns),
        }) = self
            .scopes
            .first()
            .and_then(|scope| scope.relations.get(target))
        else {
            return Ok(());
        };
        for column in names.iter().chain(assigned) {
            // `set address.city = ...` writes to a part of `address`.
            let parts = column
                .0
                .iter()
                .filter_map(|part| part.as_ident().map(named))
                .collect::<Vec<_>>();
            if !parts.iter().any(|part| contains(columns, part)) {
                let wanted = parts.last().map_or("", String::as_str);
                return Err(unknown_column(&format!("table `{name}`"), wanted, columns));
            }
        }
        Ok(())
    }

    fn check_name(&self, name: &str) -> Result<(), String> {
        let lower = name.to_lowercase();
        if ALWAYS_THERE.contains(&lower.as_str()) {
            return Ok(());
        }
        let mut known = Vec::new();
        for scope in self.scopes.iter().rev() {
            if contains(&scope.aliases, name) {
                return Ok(());
            }
            for relation in &scope.relations {
                let Some(columns) = &relation.columns else {
                    return Ok(());
                };
                if contains(columns, name) || relation.name.eq_ignore_ascii_case(name) {
                    return Ok(());
                }
                known.extend(columns.iter().cloned());
            }
        }
        if known.is_empty() {
            return Ok(());
        }
        Err(unknown_column("query", name, &known))
    }

    fn check_qualified(&self, relation: &str, column: &str) -> Result<(), String> {
        let mut names = Vec::new();
        for scope in self.scopes.iter().rev() {
            for candidate in &scope.relations {
                if candidate.name.eq_ignore_ascii_case(relation) {
                    return match &candidate.columns {
                        Some(columns)
                            if !contains(columns, column)
                                && !ALWAYS_THERE.contains(&column.to_lowercase().as_str()) =>
                        {
                            Err(unknown_column(
                                &format!("table `{relation}`"),
                                column,
                                columns,
                            ))
                        }
                        _ => Ok(()),
                    };
                }
                if candidate.name.is_empty() {
                    return Ok(());
                }
                names.push(candidate.name.as_str());
            }
        }
        let hint = closest(relation, names.into_iter());
        Err(scafra_build::with_code(
            "SCF0304",
            format!("`{relation}.{column}` names a table that the query does not read{hint}"),
        ))
    }
}

impl crate::walk::Walker for Check<'_> {
    fn enter(&mut self, query: &Query) -> Result<(), String> {
        let outer = self
            .scopes
            .last()
            .map(|scope| scope.tables.clone())
            .unwrap_or_default();
        let scope = self.schema.scope_of_query(query, &outer)?;
        self.scopes.push(scope);
        Ok(())
    }

    fn leave(&mut self) {
        self.scopes.pop();
    }

    fn expression(&mut self, expression: &Expr) -> Result<(), String> {
        match expression {
            Expr::Identifier(name) => self.check_name(&named(name)),
            Expr::CompoundIdentifier(names) => match names.as_slice() {
                [.., relation, column] => self.check_qualified(&named(relation), &named(column)),
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }
}

fn unknown_column(place: &str, wanted: &str, known: &[String]) -> String {
    let hint = closest(wanted, known.iter().map(String::as_str));
    if place == "query" {
        scafra_build::with_code(
            "SCF0304",
            format!("no table in this query has a column `{wanted}`{hint}"),
        )
    } else {
        scafra_build::with_code("SCF0304", format!("{place} has no column `{wanted}`{hint}"))
    }
}

/// `; did you mean ...?`, or nothing when no name is close.
fn closest<'a>(wanted: &str, known: impl Iterator<Item = &'a str>) -> String {
    let limit = wanted.chars().count() / 3 + 1;
    known
        .map(|name| (distance(&wanted.to_lowercase(), &name.to_lowercase()), name))
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, name)| format!("; did you mean `{name}`?"))
        .unwrap_or_default()
}

fn distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut row = (0..=right.len()).collect::<Vec<_>>();
    for (index, character) in left.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (position, other) in right.iter().enumerate() {
            let above = row[position + 1];
            row[position + 1] = (diagonal + usize::from(character != *other))
                .min(above + 1)
                .min(row[position] + 1);
            diagonal = above;
        }
    }
    row[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLES: &str = "
        create table orders (
            id bigint generated always as identity primary key,
            customer text not null,
            status text not null check (status in ('open', 'closed')),
            total_cents bigint not null
        );
        create index on orders (customer);
        create table if not exists shop.lines (id bigint, order_id bigint references orders (id), product text);
        create function touch() returns trigger as $$ begin new.updated = now(); return new; end; $$ language plpgsql;
        create trigger touch before update on orders for each row execute function touch();
        create view open_orders as select id, customer as buyer from orders where status = 'open';
        alter table orders add column note text, drop column status;
        alter table orders rename column note to remark;
        create table odd (id bigint) some new syntax;
        alter table lines rename to order_lines;
    ";

    fn schema() -> Schema {
        let mut schema = Schema::default();
        schema.apply(TABLES);
        schema
    }

    fn check(sql: &str) -> Result<Columns, String> {
        schema().check_query(sql, sql)
    }

    #[test]
    fn migrations_become_tables() {
        let schema = schema();
        let columns = |name: &str| schema.tables[name].clone().unwrap().join(" ");
        assert_eq!(columns("orders"), "id customer total_cents remark");
        assert_eq!(columns("order_lines"), "id order_id product");
        assert_eq!(columns("open_orders"), "id buyer");
        assert_eq!(schema.tables["odd"], None);
    }

    #[test]
    fn correct_queries_are_accepted() {
        for (sql, output) in [
            ("select * from orders where customer = $1", "id customer total_cents remark"),
            ("select o.id, count(*) as lines from orders o left join shop.order_lines l on l.order_id = o.id group by o.id order by lines desc", "id lines"),
            ("select customer, sum(total_cents)::bigint from orders group by 1 having sum(total_cents) > $1", "customer sum"),
            ("with big as (select id, customer c from orders where total_cents > $1) select c from big where id in (select order_id from order_lines where product = big.c)", "c"),
            ("with recursive t as (select id, 1 as depth from orders union all select t.id, depth + 1 from t where depth < 3) select depth from t", "depth"),
            ("select x.customer from (select customer from orders) x", "customer"),
            ("insert into orders (customer, total_cents) values ($1, $2) on conflict (id) do update set customer = excluded.customer returning id", "id"),
            ("update orders o set total_cents = total_cents + $1, remark = l.product from order_lines l where l.order_id = o.id returning o.id", "id"),
            ("select id from orders where id = any($1) and exists (select 1 from order_lines where order_id = orders.id)", "id"),
            ("select id, row_number() over (partition by customer order by id) as place from orders limit $1 offset $2", "id place"),
            ("select id from orders where customer = $1 union select order_id from order_lines order by id", "id"),
            ("select to_jsonb(o) as whole from orders o", "whole"),
        ] {
            match check(sql) {
                Ok(Some(names)) => assert_eq!(names.join(" "), output, "{sql}"),
                other => panic!("{sql}: {other:?}"),
            }
        }
        for sql in [
            "delete from orders where id = $1",
            "select * from odd where anything = 1",
            "select value from json_each($1)",
            "select n from generate_series(1, 10) n",
            "select table_name from information_schema.tables",
            "insert into orders (customer) select product from order_lines",
            "select current_date, now()",
        ] {
            check(sql).unwrap_or_else(|problem| panic!("{sql}: {problem}"));
        }
        // Only MySQL.
        schema()
            .check_query(
                "insert into orders (id) values ($1) on duplicate key update remark = `remark`",
                "insert into orders (id) values (?) on duplicate key update remark = `remark`",
            )
            .unwrap();
    }

    #[test]
    fn mistakes_are_named() {
        for (sql, message) in [
            (
                "select totl_cents from orders",
                "no table in this query has a column `totl_cents`; did you mean `total_cents`?",
            ),
            ("select * from order", "no table `order`"),
            (
                "select * from ordrs",
                "no table `ordrs`; did you mean `orders`?",
            ),
            (
                "select o.nme from orders o",
                "table `o` has no column `nme`",
            ),
            (
                "select x.id from orders o",
                "`x.id` names a table that the query does not read",
            ),
            ("select id from orders where status = 'open'", "`status`"),
            (
                "update orders set custmer = $1",
                "table `orders` has no column `custmer`; did you mean `customer`?",
            ),
            ("insert into orders (id, buyer) values ($1, $2)", "`buyer`"),
            (
                "select id from orders where id in (select ordr_id from order_lines)",
                "`ordr_id`; did you mean `order_id`?",
            ),
            (
                "delete from orders where custom = $1 returning id",
                "`custom`",
            ),
            ("select id from orders order by created", "`created`"),
            (
                "insert into orders (id) values ($1) on conflict (id) do update set total = 1",
                "`total`",
            ),
            ("selct 1", "cannot be read"),
        ] {
            let problem = check(sql).expect_err(sql);
            assert!(problem.contains(message), "{sql}: {problem}");
        }
    }

    /// `wrong` is not a column, and must be found wherever a column can be.
    #[test]
    fn a_mistake_is_found_everywhere() {
        let conditions = [
            "wrong = 1",
            "1 = wrong",
            "not wrong",
            "(wrong) = 1",
            "-wrong > 1",
            "wrong is null",
            "wrong is not null",
            "wrong is true",
            "wrong is not false",
            "wrong is distinct from id",
            "id is not distinct from wrong",
            "id in (1, wrong)",
            "wrong in (1)",
            "id between wrong and 2",
            "id between 1 and wrong",
            "wrong between 1 and 2",
            "customer like wrong",
            "customer not like 'a' escape wrong",
            "customer ilike wrong",
            "customer similar to wrong",
            "id = any(wrong)",
            "id > all(wrong)",
            "cast(wrong as text) = ''",
            "wrong::text = ''",
            "wrong at time zone 'utc' > now()",
            "extract(year from wrong) = 1",
            "ceil(wrong) = 1",
            "floor(wrong) = 1",
            "position('a' in wrong) = 1",
            "substring(customer from wrong for 1) = ''",
            "substring(customer from 1 for wrong) = ''",
            "trim(both 'a' from wrong) = ''",
            "trim(wrong) = ''",
            "overlay(customer placing wrong from 1) = ''",
            "customer collate \"C\" = wrong",
            "lower(wrong) = ''",
            "coalesce(id, wrong) = 1",
            "case wrong when 1 then true end",
            "case when wrong = 1 then true end",
            "case when id = 1 then wrong end",
            "case when id = 1 then true else wrong end",
            "exists (select 1 from order_lines where wrong = 1)",
            "id = (select max(wrong) from order_lines)",
            "(id, wrong) = (1, 2)",
            "id = (array[1, wrong])[1]",
            "(array[1, 2])[wrong] = 1",
            "remark -> wrong = '1'",
            "remark @> wrong",
            "id in (select id from order_lines union select wrong from order_lines)",
            "id in (select l.id from order_lines l join orders o on o.id = l.wrong)",
        ];
        let mut queries: Vec<_> = conditions
            .iter()
            .map(|condition| format!("select id from orders where {condition}"))
            .collect();
        queries.extend(
            [
                "select wrong from orders",
                "select wrong as id from orders",
                "select distinct on (wrong) id from orders",
                "select id from orders group by id, wrong",
                "select id from orders group by rollup (id, wrong)",
                "select id from orders group by id having max(wrong) > 1",
                "select id from orders order by lower(wrong)",
                "select id from orders limit (select wrong from orders)",
                "select id from orders offset (select wrong from orders)",
                "select count(*) filter (where wrong = 1) from orders",
                "select string_agg(customer, ',' order by wrong) from orders",
                "select percentile_cont(0.5) within group (order by wrong) from orders",
                "select row_number() over (partition by wrong) from orders",
                "select row_number() over (order by wrong) from orders",
                "select row_number() over w from orders window w as (order by wrong)",
                "select o.id from orders o left join order_lines l on l.wrong = o.id",
                "select o.id from orders o, lateral (select wrong as a from order_lines) l",
                "select o.id from orders o cross join lateral unnest(o.wrong) l",
                "with a as (select wrong as id from orders) select * from a",
                "select id from orders union all select wrong from orders",
                "insert into orders (id) select wrong from orders",
                "insert into orders (id) values ((select wrong from orders))",
                "insert into orders (id) values (1) returning wrong",
                "insert into orders (id) values (1) on conflict (id) do update set id = wrong",
                "insert into orders (id) values (1) on conflict (id) do update set id = 1 where wrong = 1",
                "update orders set id = wrong",
                "update orders set id = 1 where wrong = 1",
                "update orders set id = 1 returning wrong",
                "update orders set id = 1 from order_lines l where l.wrong = 1",
                "delete from orders where wrong = 1",
                "delete from orders using order_lines l where l.wrong = 1",
                "delete from orders returning wrong",
            ]
            .map(str::to_owned),
        );
        let missed: Vec<_> = queries
            .iter()
            .filter(|sql| !matches!(check(sql), Err(problem) if problem.contains("wrong`")))
            .map(|sql| format!("{sql}: {:?}", check(sql)))
            .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    /// Only a key that nothing can fill is reported, in each dialect.
    #[test]
    fn a_key_that_nothing_fills_is_known() {
        let mut schema = Schema::default();
        schema.apply(
            "
            create table notes (id text primary key, body text not null);
            create table uuids (id uuid not null primary key, body text);
            create table chars (id varchar(36) primary key collate nocase);
            create table numbers (id integer primary key, body text);
            create table counted (id int primary key autoincrement);
            create table large (id bigint primary key);
            create table serials (id bigserial primary key);
            create table identities (id bigint generated always as identity primary key);
            create table defaults (id uuid primary key default gen_random_uuid());
            create table generated (id text primary key generated always as (body) stored, body text);
            create table domains (id my_uid primary key);
            create table later (id uuid primary key);
            alter table later alter column id set default gen_random_uuid();
            create table renamed (id uuid primary key);
            alter table renamed rename to moved;
            create table added (id serial primary key);
            alter table added add column code text, add column made uuid default gen_random_uuid();
            create table filled (id text primary key, body text);
            create view seen as select id from notes;
            create table dropped (id text primary key);
            drop table dropped;
            ",
        );
        schema.apply(
            "create table filled_by_mysql (id char(36) not null default (uuid()) primary key);",
        );
        schema.apply(
            "create trigger fill after insert on filled begin update filled set id = lower(hex(randomblob(16))) where rowid = new.rowid; end;",
        );
        for (table, column) in [
            ("notes", "id"),
            ("Notes", "ID"),
            ("main.notes", "id"),
            ("uuids", "id"),
            ("chars", "id"),
            ("moved", "id"),
            ("added", "code"),
            ("notes", "body"),
        ] {
            assert!(schema.is_unfilled(table, column), "{table}.{column}");
        }
        for (table, column) in [
            ("numbers", "id"),
            ("counted", "id"),
            ("large", "id"),
            ("serials", "id"),
            ("identities", "id"),
            ("defaults", "id"),
            ("generated", "id"),
            ("domains", "id"),
            ("later", "id"),
            ("renamed", "id"),
            ("added", "made"),
            ("filled", "id"),
            ("filled_by_mysql", "id"),
            ("seen", "id"),
            ("dropped", "id"),
            ("odd", "id"),
            ("missing", "id"),
        ] {
            assert!(!schema.is_unfilled(table, column), "{table}.{column}");
        }
    }

    #[test]
    fn an_entity_must_fit_its_table() {
        let schema = schema();
        schema
            .check_table("orders", ["id", "customer"].into_iter())
            .unwrap();
        schema
            .check_table("shop.odd", ["id", "any"].into_iter())
            .unwrap();
        let problem = schema
            .check_table("orders", ["id", "custumer"].into_iter())
            .unwrap_err();
        assert!(problem.contains("did you mean `customer`?"), "{problem}");
        assert!(schema.check_table("invoices", ["id"].into_iter()).is_err());
    }
}
