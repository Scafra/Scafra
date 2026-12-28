//! `#[derive(Entity)]`, `#[derive(Row)]`, `#[derive(Id)]` and `#[derive(DbEnum)]`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    punctuated::Punctuated, Data, DeriveInput, Error, Fields, Ident, LitStr, Meta, Result, Token,
    Type,
};

use crate::{
    checked::Tables,
    validate::{public_name, serde_option},
};

struct Column {
    field: Ident,
    /// The name in JSON.
    public: String,
    ty: Type,
    name: String,
    json: bool,
    /// A type of PostgreSQL that is read and written as text.
    as_text: Option<String>,
    role: Role,
    /// The name that clients use, for `#[search]`.
    search: Option<String>,
    /// The entity that this column points at.
    parent: Option<Type>,
    /// The column says whose row it is.
    tenant: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Id,
    /// The application chooses the id, not the database.
    AssignedId,
    Version,
    Created,
    Updated,
    Value,
}

impl Column {
    fn is_id(&self) -> bool {
        matches!(self.role, Role::Id | Role::AssignedId)
    }
}

fn role(attribute: &syn::Attribute) -> Result<Option<Role>> {
    let role = if attribute.path().is_ident("id") {
        if !matches!(attribute.meta, Meta::Path(_)) {
            let option: Ident = attribute.parse_args()?;
            if option != "assigned" {
                return Err(Error::new_spanned(
                    option,
                    "expected `#[id]`, or `#[id(assigned)]` when the application chooses the id",
                ));
            }
            return Ok(Some(Role::AssignedId));
        }
        Role::Id
    } else if attribute.path().is_ident("version") {
        Role::Version
    } else if attribute.path().is_ident("created_at") {
        Role::Created
    } else if attribute.path().is_ident("updated_at") {
        Role::Updated
    } else {
        return Ok(None);
    };
    attribute.meta.require_path_only()?;
    Ok(Some(role))
}

fn columns(input: &DeriveInput, derive: &str) -> Result<Vec<Column>> {
    crate::parse::reject_generics(&input.generics)?;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            format!("{derive} can only be derived for a struct"),
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(
            &input.ident,
            format!("{derive} needs a struct with named fields"),
        ));
    };
    let rename_all = serde_option(&input.attrs, "rename_all", "deserialize")?;
    let mut columns = Vec::new();
    for field in &fields.named {
        let Some(name) = field.ident.clone() else {
            continue;
        };
        let mut column = Column {
            public: public_name(field, rename_all.as_deref())?,
            name: name.to_string().trim_start_matches("r#").to_owned(),
            field: name,
            ty: field.ty.clone(),
            json: false,
            as_text: None,
            role: Role::Value,
            search: None,
            parent: None,
            tenant: false,
        };
        for attribute in &field.attrs {
            if let Some(role) = role(attribute)? {
                if column.role != Role::Value {
                    return Err(Error::new_spanned(
                        attribute,
                        "a field can only be one of `#[id]`, `#[version]`, `#[created_at]` and `#[updated_at]`",
                    ));
                }
                column.role = role;
            } else if attribute.path().is_ident("search") {
                attribute.meta.require_path_only()?;
                column.search = Some(column.public.clone());
            } else if attribute.path().is_ident("tenant") {
                attribute.meta.require_path_only()?;
                if !matches!(&column.ty, Type::Path(path)
                    if path.path.segments.last().is_some_and(|last| last.ident == "String"))
                {
                    return Err(Error::new_spanned(
                        &column.ty,
                        "the field with `#[tenant]` must be a `String`",
                    ));
                }
                column.tenant = true;
            } else if attribute.path().is_ident("belongs_to") {
                column.parent = Some(attribute.parse_args()?);
            } else if attribute.path().is_ident("column") {
                for option in
                    attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?
                {
                    match &option {
                        Meta::Path(path) if path.is_ident("json") => column.json = true,
                        Meta::NameValue(value) if value.path.is_ident("name") => {
                            column.name = text(&value.value)?.value();
                        }
                        Meta::NameValue(value) if value.path.is_ident("text") => {
                            let kind = text(&value.value)?;
                            if !is_type_name(&kind.value()) {
                                return Err(Error::new_spanned(kind, "invalid name of a type"));
                            }
                            column.as_text = Some(kind.value());
                        }
                        _ => {
                            return Err(Error::new_spanned(
                                option,
                                "unknown column option; expected `name = \"...\"`, `text = \"...\"` or `json`",
                            ))
                        }
                    }
                }
            }
        }
        if column.name.is_empty() || column.name.contains(['"', '`', '\0']) {
            return Err(Error::new_spanned(&column.field, "invalid column name"));
        }
        columns.push(column);
    }
    if let Some(second) = columns.iter().filter(|column| column.tenant).nth(1) {
        return Err(Error::new_spanned(
            &second.field,
            "a row belongs to one tenant only",
        ));
    }
    if let Some(wrong) = columns
        .iter()
        .find(|column| column.tenant && column.role != Role::Value)
    {
        return Err(Error::new_spanned(
            &wrong.field,
            "the tenant cannot also be the id or another value that Scafra sets",
        ));
    }
    for role in [Role::Version, Role::Created, Role::Updated] {
        if let Some(second) = columns.iter().filter(|column| column.role == role).nth(1) {
            return Err(Error::new_spanned(
                &second.field,
                "only one field can have this attribute",
            ));
        }
    }
    Ok(columns)
}

/// It becomes a part of statements.
fn is_type_name(name: &str) -> bool {
    let allowed = |character: char| {
        character.is_alphanumeric() || matches!(character, '_' | '.' | ' ' | '"' | '(' | ')' | ',')
    };
    !name.trim().is_empty() && name.chars().all(allowed)
}

fn text(value: &syn::Expr) -> Result<LitStr> {
    match value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(text),
            ..
        }) => Ok(text.clone()),
        other => Err(Error::new_spanned(other, "expected text in quotes")),
    }
}

/// The type that the database sees.
fn stored_type(column: &Column) -> TokenStream {
    let ty = &column.ty;
    if column.json && is_option(ty) {
        // Nothing is `null` of the database, and also of JSON.
        let json = quote!(::scafra::data::sqlx::types::Json<#ty>);
        quote!(::core::option::Option<#json>)
    } else if column.json {
        quote!(::scafra::data::sqlx::types::Json<#ty>)
    } else {
        quote!(#ty)
    }
}

/// The bounds keep the implementation away from databases that do not have the
/// types of the fields, such as lists outside PostgreSQL.
fn readable(columns: &[Column]) -> TokenStream {
    let bounds = columns.iter().map(|column| {
        let ty = stored_type(column);
        quote! {
            #ty: ::scafra::data::sqlx::Type<__D>
                + for<'__r> ::scafra::data::sqlx::Decode<'__r, __D>,
        }
    });
    quote!(#(#bounds)*)
}

fn from_query(name: &Ident, columns: &[Column]) -> TokenStream {
    let sqlx = quote!(::scafra::data::sqlx);
    let fields = columns.iter().map(|column| {
        let field = &column.field;
        let ty = stored_type(column);
        let name = &column.name;
        let value = quote! {
            <__D as ::scafra::data::Driver>::column::<#ty>(row, #name)?
        };
        if column.json && is_option(&column.ty) {
            quote!(#field: #value.and_then(|value| value.0))
        } else if column.json {
            quote!(#field: #value.0)
        } else {
            quote!(#field: #value)
        }
    });
    let names = columns.iter().map(|column| &column.name);
    let bounds = readable(columns);
    let tenant = columns.iter().any(|column| column.tenant);
    quote! {
        #[automatically_derived]
        impl<__D: ::scafra::data::Driver> ::scafra::data::FromQuery<__D> for #name
        where
            #bounds
        {
            const COLUMNS: ::core::option::Option<&'static [&'static str]> =
                ::core::option::Option::Some(&[#(#names),*]);
            const TENANT: bool = #tenant;

            fn from_query(
                row: &<__D as #sqlx::Database>::Row,
            ) -> ::core::result::Result<Self, #sqlx::Error> {
                ::core::result::Result::Ok(Self { #(#fields),* })
            }
        }
    }
}

pub(crate) fn expand_row(input: DeriveInput) -> Result<TokenStream> {
    Ok(from_query(&input.ident, &columns(&input, "Row")?))
}

/// `#[entity(table = "orders")]`.
struct Table {
    name: LitStr,
    /// Where its migrations are, when it is in a second database.
    migrations: Option<LitStr>,
    unchecked: bool,
}

impl Table {
    fn read(input: &DeriveInput) -> Result<Self> {
        let (mut name, mut migrations, mut unchecked) = (None, None, false);
        for attribute in input
            .attrs
            .iter()
            .filter(|attribute| attribute.path().is_ident("entity"))
        {
            for option in
                attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?
            {
                match &option {
                    Meta::NameValue(value) if value.path.is_ident("table") => {
                        name = Some(text(&value.value)?);
                    }
                    Meta::NameValue(value) if value.path.is_ident("migrations") => {
                        migrations = Some(text(&value.value)?);
                    }
                    Meta::Path(path) if path.is_ident("unchecked") => unchecked = true,
                    _ => {
                        return Err(Error::new_spanned(
                            option,
                            "expected `#[entity(table = \"orders\")]`, and `migrations = \"...\"` or `unchecked` when the table is not in `migrations`",
                        ))
                    }
                }
            }
        }
        let name = name.ok_or_else(|| {
            Error::new_spanned(
                &input.ident,
                "add the name of the table, for example `#[entity(table = \"orders\")]`",
            )
        })?;
        if name
            .value()
            .split('.')
            .any(|part| part.is_empty() || part.contains(['"', '`', '\0']))
        {
            return Err(Error::new_spanned(&name, "invalid table name"));
        }
        Ok(Self {
            name,
            migrations,
            unchecked,
        })
    }

    /// Compares the fields with the migrations.
    fn check(&self, columns: &[Column]) -> Result<TokenStream> {
        if self.unchecked {
            return Ok(quote!());
        }
        let tables = Tables::read(self.migrations.as_ref())?;
        let table = self.name.value();
        tables
            .check_table(&table, std::iter::empty())
            .map_err(|problem| {
                Error::new_spanned(
                    &self.name,
                    format!("{problem}\nFor a table that is made elsewhere, add `migrations = \"...\"` or `unchecked`"),
                )
            })?;
        for column in columns {
            tables
                .check_table(&table, std::iter::once(column.name.as_str()))
                .map_err(|problem| Error::new_spanned(&column.field, problem))?;
        }
        // The insert leaves out a key that the database chooses. SQLite then
        // saves the row without a key, and the others refuse it.
        if let Some(id) = columns.iter().find(|column| column.role == Role::Id) {
            if tables.is_unfilled(&table, &id.name) {
                return Err(Error::new_spanned(&id.field, unfilled_key(&table, id)));
            }
        }
        Ok(tables.track())
    }
}

fn unfilled_key(table: &str, id: &Column) -> String {
    let field = &id.field;
    let uuid = if is_uuid(&id.ty) {
        ", for example `Uuid::new_v4()` with the `uuid` feature of `scafra` and `v4` of the `uuid` crate"
    } else {
        ""
    };
    format!(
        "`#[id]` means that the database chooses `{field}`, but the migrations give column `{}` of table `{table}` no default, identity or trigger: SQLite would save rows without a key, and the other databases refuse them. Write `#[id(assigned)]` and set the key in the application{uuid}, or give the column a default in a migration",
        id.name
    )
}

/// `Uuid`, `uuid::Uuid` or `Option<Uuid>`, as it is written.
fn is_uuid(ty: &Type) -> bool {
    matches!(inner_of_option(ty), Type::Path(path)
        if path.path.segments.last().is_some_and(|last| last.ident == "Uuid"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Postgres,
    MySql,
    Sqlite,
}

impl Dialect {
    fn quote(self, name: &str) -> String {
        match self {
            Self::MySql => format!("`{name}`"),
            Self::Postgres | Self::Sqlite => format!("\"{name}\""),
        }
    }

    /// The column in a list of what is read.
    fn read(self, column: &Column) -> String {
        let name = self.quote(&column.name);
        if self == Self::Postgres && column.as_text.is_some() {
            format!("{name}::text as {name}")
        } else {
            name
        }
    }

    /// The parameter for the column.
    fn write(self, column: &Column, parameter: String) -> String {
        match &column.as_text {
            Some(kind) if self == Self::Postgres => format!("{parameter}::text::{kind}"),
            _ => parameter,
        }
    }

    fn parameter(self, position: usize) -> String {
        match self {
            Self::MySql => "?".to_owned(),
            Self::Postgres | Self::Sqlite => format!("${position}"),
        }
    }

    fn now(self) -> &'static str {
        match self {
            Self::Postgres => "now()",
            Self::MySql => "now(6)",
            Self::Sqlite => "strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')",
        }
    }

    /// Written as `Statements` for this dialect.
    fn statements(self, table: &str, columns: &[Column], id: &Column) -> TokenStream {
        let table = table
            .split('.')
            .map(|part| self.quote(part))
            .collect::<Vec<_>>()
            .join(".");
        let names = |columns: &[&Column]| {
            columns
                .iter()
                .map(|column| self.quote(&column.name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let all = columns
            .iter()
            .map(|column| self.read(column))
            .collect::<Vec<_>>()
            .join(", ");
        let id_name = self.quote(&id.name);
        let returning = if self == Self::MySql {
            String::new()
        } else {
            format!(" returning {all}")
        };

        let inserted = columns
            .iter()
            .filter(|column| column.role != Role::Id)
            .collect::<Vec<_>>();
        let mut position = 0;
        let mut next = || {
            position += 1;
            self.parameter(position)
        };
        let values = inserted
            .iter()
            .map(|column| match column.role {
                Role::Created | Role::Updated => self.now().to_owned(),
                _ => self.write(column, next()),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let insert = if inserted.is_empty() && self != Self::MySql {
            format!("insert into {table} default values{returning}")
        } else {
            let names = names(&inserted);
            format!("insert into {table} ({names}) values ({values}){returning}")
        };
        let inserted = if self == Self::MySql && id.role == Role::Id {
            let sql = format!("select {all} from {table} where {id_name} = last_insert_id()");
            quote!(::core::option::Option::Some(#sql))
        } else {
            quote!(::core::option::Option::None)
        };

        let mut position = 0;
        let mut next = || {
            position += 1;
            self.parameter(position)
        };
        let mut assignments = columns
            .iter()
            .filter(|column| matches!(column.role, Role::Value) && !column.tenant)
            .map(|column| {
                let value = self.write(column, next());
                format!("{} = {value}", self.quote(&column.name))
            })
            .collect::<Vec<_>>();
        let version = columns.iter().find(|column| column.role == Role::Version);
        if let Some(version) = version {
            let name = self.quote(&version.name);
            assignments.push(format!("{name} = {name} + 1"));
        }
        if let Some(updated) = columns.iter().find(|column| column.role == Role::Updated) {
            assignments.push(format!("{} = {}", self.quote(&updated.name), self.now()));
        }
        if assignments.is_empty() {
            assignments.push(format!("{id_name} = {id_name}"));
        }
        let mut update = format!(
            "update {table} set {} where {id_name} = {}",
            assignments.join(", "),
            next()
        );
        if let Some(version) = version {
            update.push_str(&format!(" and {} = {}", self.quote(&version.name), next()));
        }
        let tenant = columns
            .iter()
            .find(|column| column.tenant)
            .map(|column| self.quote(&column.name));
        // The condition with its parameter, for each place.
        let mine = |start: &str, parameter: String| {
            tenant.as_ref().map_or_else(String::new, |tenant| {
                format!(" {start} {tenant} = {parameter}")
            })
        };
        if tenant.is_some() {
            update.push_str(&mine("and", next()));
        }
        update.push_str(&returning);

        let versioned = version.is_some();
        let (first, second) = (self.parameter(1), self.parameter(2));
        let select = format!("select {all} from {table}");
        let and_mine = mine("and", second.clone());
        let where_mine = mine("where", first.clone());
        let find = format!("{select} where {id_name} = {first}{and_mine}");
        let delete = format!("delete from {table} where {id_name} = {first}{and_mine}");
        let (limit, offset) = if tenant.is_some() {
            (second, self.parameter(3))
        } else {
            (first, second)
        };
        let list = format!("{select}{where_mine} order by {id_name} limit {limit} offset {offset}");
        let count = format!("select count(*) from {table}{where_mine}");
        let tenant = match &tenant {
            Some(tenant) => quote!(::core::option::Option::Some(#tenant)),
            None => quote!(::core::option::Option::None),
        };
        quote! {
            ::scafra::data::__private::Statements {
                select: #select,
                id: #id_name,
                insert: #insert,
                inserted: #inserted,
                find: #find,
                update: #update,
                delete: #delete,
                list: #list,
                count: #count,
                versioned: #versioned,
                tenant: #tenant,
            }
        }
    }
}

pub(crate) fn expand_entity(input: DeriveInput) -> Result<TokenStream> {
    let columns = columns(&input, "Entity")?;
    let table = Table::read(&input)?;
    let check = table.check(&columns)?;
    let ids = columns
        .iter()
        .filter(|column| column.is_id())
        .collect::<Vec<_>>();
    let [id] = ids.as_slice() else {
        return Err(Error::new_spanned(
            &input.ident,
            "an entity needs exactly one field with `#[id]`",
        ));
    };
    let table_name = table.name.value();
    let statements = [Dialect::Postgres, Dialect::MySql, Dialect::Sqlite]
        .map(|dialect| dialect.statements(&table_name, &columns, id));

    let bind = |column: &Column| {
        let field = &column.field;
        if column.tenant {
            // Not what the entity says, so nobody can write for another one.
            return quote! {
                <__D as ::scafra::data::Driver>::bind(
                    arguments,
                    ::scafra::data::__private::current_tenant()?,
                )?;
            };
        }
        let value = if column.json && is_option(&column.ty) {
            quote!(self.#field.as_ref().map(::scafra::data::sqlx::types::Json))
        } else if column.json {
            quote!(::scafra::data::sqlx::types::Json(&self.#field))
        } else {
            quote!(&self.#field)
        };
        quote!(<__D as ::scafra::data::Driver>::bind(arguments, #value)?;)
    };
    let bind_insert = columns
        .iter()
        .filter(|column| matches!(column.role, Role::AssignedId | Role::Version | Role::Value))
        .map(bind);
    let of = |role: Role| columns.iter().filter(move |column| column.role == role);
    let bind_update = of(Role::Value).filter(|column| !column.tenant).map(bind);
    let bind_version = of(Role::Version).map(bind);
    let bind_tenant = columns.iter().find(|column| column.tenant).map(|column| {
        let bind = bind(column);
        quote! {
            fn bind_tenant(arguments: &mut <__D as ::scafra::data::sqlx::Database>::Arguments)
                -> ::core::result::Result<(), ::scafra::data::__private::BoxDynError>
            {
                #bind
                ::core::result::Result::Ok(())
            }
        }
    });
    let name = &input.ident;
    let id_field = &id.field;
    let id_type = &id.ty;
    let row = from_query(name, &columns);
    let readable = readable(&columns);
    let writable = columns.iter().map(|column| {
        let ty = &column.ty;
        if column.json && is_option(ty) {
            let ty = inner_of_option(ty);
            quote! {
                for<'__q> ::core::option::Option<::scafra::data::sqlx::types::Json<&'__q #ty>>:
                    ::scafra::data::sqlx::Type<__D>
                    + ::scafra::data::sqlx::Encode<'__q, __D>,
            }
        } else if column.json {
            quote! {
                for<'__q> ::scafra::data::sqlx::types::Json<&'__q #ty>:
                    ::scafra::data::sqlx::Type<__D>
                    + ::scafra::data::sqlx::Encode<'__q, __D>,
            }
        } else {
            quote!(for<'__q> #ty: ::scafra::data::sqlx::Encode<'__q, __D>,)
        }
    });
    let result = quote! {
        ::core::result::Result<(), ::scafra::data::__private::BoxDynError>
    };
    let arguments = quote!(arguments: &mut <__D as ::scafra::data::sqlx::Database>::Arguments);

    let searchable = columns
        .iter()
        .filter_map(|column| column.search.as_ref().map(|name| (column, name)))
        .collect::<Vec<_>>();
    let search_columns = searchable.iter().map(|(column, name)| {
        let column = &column.name;
        quote!(::scafra::data::SearchColumn { name: #name, column: #column })
    });
    let search_types = searchable
        .iter()
        .map(|(column, _)| inner_of_option(&column.ty))
        .collect::<Vec<_>>();
    let indexes = 0..searchable.len();
    let search_indexes = quote!(#(#indexes => { let _: #search_types =
        ::scafra::data::__private::read_value(value)?; })*);
    let indexes = 0..searchable.len();
    let search_bindings = quote!(#(#indexes => <__D as ::scafra::data::Driver>::bind(
        arguments,
        ::scafra::data::__private::read_value::<#search_types>(value)
            .map_err(|_| "the value has the wrong type")?,
    )?,)*);
    let search_bounds = search_types.iter().map(|ty| {
        quote! {
            #ty: ::scafra::data::sqlx::Type<__D>
                + for<'__q> ::scafra::data::sqlx::Encode<'__q, __D>,
        }
    });

    let fields = columns.iter().map(|column| {
        let name = &column.public;
        let role = Ident::new(
            match column.role {
                _ if column.tenant => "Tenant",
                Role::Id => "Id",
                Role::AssignedId => "AssignedId",
                Role::Version => "Version",
                Role::Created => "Created",
                Role::Updated => "Updated",
                Role::Value => "Value",
            },
            proc_macro2::Span::call_site(),
        );
        let parent = match &column.parent {
            Some(parent) => quote!(::core::option::Option::Some(
                <#parent as ::scafra::data::Entity>::TABLE
            )),
            None => quote!(::core::option::Option::None),
        };
        quote! {
            ::scafra::data::EntityField {
                name: #name,
                role: ::scafra::data::FieldRole::#role,
                parent: #parent,
            }
        }
    });
    let entity_name = &input.ident;
    let parents = columns.iter().filter_map(|column| {
        let parent = column.parent.as_ref()?;
        let (field, name) = (&column.field, &column.name);
        Some(quote! {
            #[automatically_derived]
            impl ::scafra::data::BelongsTo<#parent> for #entity_name {
                const COLUMN: &'static str = #name;

                fn parent_id(&self) -> &<#parent as ::scafra::data::Entity>::Id {
                    &self.#field
                }
            }
        })
    });
    let parents = parents.collect::<Vec<_>>();
    Ok(quote! {
        #check
        #row

        #[automatically_derived]
        impl ::scafra::data::Entity for #name {
            type Id = #id_type;
            const TABLE: &'static str = #table_name;
            const SEARCH: &'static [::scafra::data::SearchColumn] = &[#(#search_columns),*];
            const FIELDS: &'static [::scafra::data::EntityField] = &[#(#fields),*];

            fn id(&self) -> &Self::Id {
                &self.#id_field
            }

            #[allow(unused_variables)]
            fn check_search(
                column: usize,
                value: &str,
            ) -> ::core::result::Result<(), ::scafra::data::__private::WrongValue> {
                match column {
                    #search_indexes
                    _ => return ::core::result::Result::Err(::scafra::data::__private::WrongValue),
                }
                #[allow(unreachable_code)]
                ::core::result::Result::Ok(())
            }
        }

        #[automatically_derived]
        impl<__D: ::scafra::data::Driver> ::scafra::data::__private::Stored<__D> for #name
        where
            #readable
            #(#writable)*
            #(#search_bounds)*
        {
            const STATEMENTS: [::scafra::data::__private::Statements; 3] = [#(#statements),*];

            fn bind_id(id: &Self::Id, #arguments) -> #result {
                <__D as ::scafra::data::Driver>::bind(arguments, id)
            }

            #bind_tenant

            #[allow(unused_variables)]
            fn bind_insert(&self, #arguments) -> #result {
                #(#bind_insert)*
                ::core::result::Result::Ok(())
            }

            fn bind_update(&self, #arguments) -> #result {
                #(#bind_update)*
                <__D as ::scafra::data::Driver>::bind(arguments, &self.#id_field)?;
                #(#bind_version)*
                ::core::result::Result::Ok(())
            }

            #[allow(unused_variables)]
            fn bind_search(column: usize, value: &str, #arguments) -> #result {
                match column {
                    #search_bindings
                    _ => return ::core::result::Result::Err("unknown column".into()),
                }
                #[allow(unreachable_code)]
                ::core::result::Result::Ok(())
            }
        }

        #(#parents)*
    })
}

fn is_option(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == "Option"))
}

/// A filter compares with a value, also when the column can be empty.
fn inner_of_option(ty: &Type) -> Type {
    if let Type::Path(path) = ty {
        if let Some(segment) = path.path.segments.last() {
            if let (true, syn::PathArguments::AngleBracketed(arguments)) =
                (segment.ident == "Option", &segment.arguments)
            {
                if let Some(syn::GenericArgument::Type(inner)) = arguments.args.first() {
                    return inner.clone();
                }
            }
        }
    }
    ty.clone()
}

/// `Type`, `Encode` and `Decode` for a type that is saved as another one, in
/// every database that has the other one.
fn column_type(
    name: &Ident,
    inner: &TokenStream,
    encode: &TokenStream,
    decode: &TokenStream,
) -> TokenStream {
    let sqlx = quote!(::scafra::data::sqlx);
    let private = quote!(::scafra::data::__private);
    quote! {
        ::scafra::__scafra_if_data! {
            #[automatically_derived]
            impl<__D: ::scafra::data::Driver> #sqlx::Type<__D> for #name
            where
                #inner: #sqlx::Type<__D>,
            {
                fn type_info() -> <__D as #sqlx::Database>::TypeInfo {
                    <#inner as #sqlx::Type<__D>>::type_info()
                }
                fn compatible(ty: &<__D as #sqlx::Database>::TypeInfo) -> bool {
                    <#inner as #sqlx::Type<__D>>::compatible(ty)
                }
            }

            #[automatically_derived]
            impl<'__q, __D: ::scafra::data::Driver> #sqlx::Encode<'__q, __D> for #name
            where
                #inner: #sqlx::Encode<'__q, __D>,
            {
                fn encode_by_ref(
                    &self,
                    buffer: &mut <__D as #sqlx::Database>::ArgumentBuffer,
                ) -> ::core::result::Result<#private::IsNull, #private::BoxDynError> {
                    #encode
                }
            }

            #[automatically_derived]
            impl<'__r, __D: ::scafra::data::Driver> #sqlx::Decode<'__r, __D> for #name
            where
                #inner: #sqlx::Decode<'__r, __D>,
            {
                fn decode(
                    value: <__D as #sqlx::Database>::ValueRef<'__r>,
                ) -> ::core::result::Result<Self, #private::BoxDynError> {
                    let value = <#inner as #sqlx::Decode<'__r, __D>>::decode(value)?;
                    #decode
                }
            }

            #[automatically_derived]
            impl<__D: ::scafra::data::Driver> ::scafra::data::FromQuery<__D> for #name
            where
                Self: #sqlx::Type<__D> + for<'__r> #sqlx::Decode<'__r, __D>,
            {
                fn from_query(
                    row: &<__D as #sqlx::Database>::Row,
                ) -> ::core::result::Result<Self, #sqlx::Error> {
                    <__D as ::scafra::data::Driver>::first(row)
                }
            }
        }
    }
}

/// `#[derive(DbEnum)]`: an enum that is saved as text.
pub(crate) fn expand_db_enum(input: DeriveInput) -> Result<TokenStream> {
    crate::parse::reject_generics(&input.generics)?;
    let Data::Enum(data) = &input.data else {
        return Err(Error::new_spanned(
            &input.ident,
            "DbEnum can only be derived for an enum",
        ));
    };
    let rename_all = serde_option(&input.attrs, "rename_all", "deserialize")?;
    let mut names = Vec::<String>::new();
    let mut variants = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(Error::new_spanned(
                variant,
                "a value that is saved as text cannot hold other values",
            ));
        }
        let name = match serde_option(&variant.attrs, "rename", "deserialize")? {
            Some(name) => name,
            None => rename_variant(&variant.ident.to_string(), rename_all.as_deref()),
        };
        if names.contains(&name) {
            return Err(Error::new_spanned(
                variant,
                format!("two values are saved as `{name}`"),
            ));
        }
        names.push(name);
        variants.push(&variant.ident);
    }
    let name = &input.ident;
    let title = name.to_string();
    let columns = column_type(
        name,
        &quote!(::std::string::String),
        &quote! {
            <::std::string::String as ::scafra::data::sqlx::Encode<'__q, __D>>::encode(
                ::std::string::String::from(self.as_str()),
                buffer,
            )
        },
        &quote! {
            match value.as_str() {
                #(#names => ::core::result::Result::Ok(Self::#variants),)*
                _ => ::core::result::Result::Err(
                    ::core::concat!("the column holds a value that is not in `", #title, "`").into(),
                ),
            }
        },
    );
    Ok(quote! {
        #[automatically_derived]
        impl #name {
            /// The text in the database, which is also the text in JSON.
            pub const fn as_str(&self) -> &'static str {
                match *self {
                    #(Self::#variants => #names,)*
                }
            }
        }

        #columns
    })
}

/// The rules of `#[serde(rename_all)]` for the values of an enum.
fn rename_variant(name: &str, rule: Option<&str>) -> String {
    let words = |separator: char| {
        let mut text = String::new();
        for (index, character) in name.char_indices() {
            if index > 0 && character.is_uppercase() {
                text.push(separator);
            }
            text.push(character);
        }
        text
    };
    match rule {
        Some("lowercase") => name.to_lowercase(),
        Some("UPPERCASE") => name.to_uppercase(),
        Some("camelCase") => {
            let mut characters = name.chars();
            characters
                .next()
                .map(|first| first.to_lowercase().chain(characters).collect())
                .unwrap_or_default()
        }
        Some("snake_case") => words('_').to_lowercase(),
        Some("SCREAMING_SNAKE_CASE") => words('_').to_uppercase(),
        Some("kebab-case") => words('-').to_lowercase(),
        Some("SCREAMING-KEBAB-CASE") => words('-').to_uppercase(),
        _ => name.to_owned(),
    }
}

/// `#[derive(Id)] struct OrderId(i64);`
pub(crate) fn expand_id(input: DeriveInput) -> Result<TokenStream> {
    crate::parse::reject_generics(&input.generics)?;
    let name = &input.ident;
    let field = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => fields.unnamed.first(),
            _ => None,
        },
        _ => None,
    };
    let Some(inner) = field.map(|field| &field.ty) else {
        return Err(Error::new_spanned(
            name,
            "Id can only be derived for a struct around one value, for example `struct OrderId(i64);`",
        ));
    };
    let title = name.to_string();
    let columns = column_type(
        name,
        &quote!(#inner),
        &quote!(<#inner as ::scafra::data::sqlx::Encode<'__q, __D>>::encode_by_ref(&self.0, buffer)),
        &quote!(::core::result::Result::Ok(Self(value))),
    );
    let serde = quote!(::scafra::__private::serde);
    Ok(quote! {
        impl ::core::convert::From<#inner> for #name {
            fn from(value: #inner) -> Self {
                Self(value)
            }
        }

        impl ::core::fmt::Display for #name {
            fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::fmt::Display::fmt(&self.0, formatter)
            }
        }

        impl #serde::Serialize for #name {
            fn serialize<S: #serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                #serde::Serialize::serialize(&self.0, serializer)
            }
        }

        impl<'de> #serde::Deserialize<'de> for #name {
            fn deserialize<D: #serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::core::result::Result<Self, D::Error> {
                <#inner as #serde::Deserialize<'de>>::deserialize(deserializer).map(Self)
            }
        }

        ::scafra::__scafra_if_openapi! {
            impl ::scafra::web::openapi::schemars::JsonSchema for #name {
                fn inline_schema() -> bool {
                    true
                }
                fn schema_name() -> ::std::borrow::Cow<'static, str> {
                    #title.into()
                }
                fn json_schema(
                    generator: &mut ::scafra::web::openapi::schemars::SchemaGenerator,
                ) -> ::scafra::web::openapi::schemars::Schema {
                    <#inner as ::scafra::web::openapi::schemars::JsonSchema>::json_schema(generator)
                }
            }
        }

        #columns
    })
}
