//! `#[repository]` on a trait writes an implementation on SQLx.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Error, FnArg, GenericArgument, ItemTrait, LitStr, Pat, PathArguments, Result, ReturnType,
    TraitItem, TraitItemFn, Type, TypeParamBound,
};

use crate::{checked::Tables, route::is, sql::Statement};

pub(crate) fn expand_repository_trait(
    attr: TokenStream,
    mut item: ItemTrait,
) -> Result<TokenStream> {
    let options = scafra_build::RepositoryOptions::parse(attr)?;
    let driver = format_ident!("{}", options.driver.unwrap_or("DefaultDriver"));
    let driver = quote!(::scafra::data::#driver);
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &item.generics,
            "a repository trait cannot be generic",
        ));
    }
    let mut markers = Vec::new();
    for attribute in item
        .attrs
        .iter()
        .filter(|attribute| is(attribute, "qualifier"))
    {
        markers.push(attribute.parse_args()?);
    }
    item.attrs.retain(|attribute| !is(attribute, "qualifier"));
    // A qualifier means another database, which has its own migrations.
    let tables = if options.migrations.is_some() || markers.is_empty() {
        Tables::read(options.migrations.as_ref())?
    } else {
        Tables::default()
    };
    let tracked = tables.track();
    let markers = crate::parse::use_markers(&markers);
    let name = &item.ident;
    let visibility = &item.vis;
    let implementation = format_ident!("{name}Sqlx");
    let mut inherited = Vec::new();
    for bound in &item.supertraits {
        if let Some((entity, id)) = known_trait(bound, "Crud", "`Crud<Order, OrderId>`")? {
            inherited.push(implement_crud(&implementation, &driver, entity, id));
        }
        if let Some((parent, child)) =
            known_trait(bound, "ChildrenOf", "`ChildrenOf<Order, OrderLine>`")?
        {
            inherited.push(implement_children(&implementation, parent, child));
        }
    }
    let mut methods = Vec::new();
    for member in &mut item.items {
        let TraitItem::Fn(method) = member else {
            continue;
        };
        let query = method
            .attrs
            .iter()
            .position(|attribute| is(attribute, "query"))
            .map(|index| method.attrs.remove(index));
        match query {
            Some(query) => {
                if method.default.is_some() {
                    return Err(Error::new_spanned(
                        &method.sig,
                        "a method with `#[query]` cannot also have a body",
                    ));
                }
                methods.push(query_method(
                    method,
                    &query.parse_args()?,
                    &driver,
                    &tables,
                )?);
            }
            None if method.default.is_some() => {}
            None => return Err(Error::new_spanned(
                &method.sig,
                "add `#[query(\"select ...\")]` or a body, so Scafra knows what the method does",
            )),
        }
    }
    item.supertraits
        .push(syn::parse_quote!(::core::marker::Send));
    item.supertraits
        .push(syn::parse_quote!(::core::marker::Sync));
    let documentation = format!("[`{name}`] on SQLx. Written by `#[repository]`.");
    Ok(quote! {
        ::scafra::__scafra_require_data! {
        #[::scafra::data::async_trait]
        #item
        #markers

        #[doc = #documentation]
        #[derive(Clone)]
        #visibility struct #implementation {
            db: ::scafra::data::Db<#driver>,
        }

        impl #implementation {
            pub fn new(db: ::scafra::data::Db<#driver>) -> Self {
                Self { db }
            }
        }

        #tracked
        #(#inherited)*

        #[::scafra::data::async_trait]
        impl #name for #implementation {
            #(#methods)*
        }

        ::scafra::core::__private::inventory::submit! {
            ::scafra::core::ComponentRegistration {
                name: stringify!(#implementation),
                kind: ::scafra::core::ComponentKind::Service,
            }
        }
        }
    })
}

/// `#[query("select ...")]` or `#[query(unchecked, "select ...")]`.
struct Query {
    source: LitStr,
    unchecked: bool,
}

impl syn::parse::Parse for Query {
    fn parse(input: syn::parse::ParseStream<'_>) -> Result<Self> {
        let unchecked = input.peek(syn::Ident);
        if unchecked {
            let option: syn::Ident = input.parse()?;
            if option != "unchecked" {
                return Err(Error::new_spanned(
                    option,
                    "expected SQL in quotes, or `unchecked` before it",
                ));
            }
            input.parse::<syn::Token![,]>()?;
        }
        Ok(Self {
            source: input.parse()?,
            unchecked,
        })
    }
}

/// The two types of a trait that Scafra can implement.
fn known_trait<'a>(
    bound: &'a TypeParamBound,
    name: &str,
    example: &str,
) -> Result<Option<(&'a Type, &'a Type)>> {
    let TypeParamBound::Trait(bound) = bound else {
        return Ok(None);
    };
    let Some(segment) = bound.path.segments.last() else {
        return Ok(None);
    };
    if segment.ident != name {
        return Ok(None);
    }
    match generic_types(&segment.arguments).as_slice() {
        [first, second] => Ok(Some((first, second))),
        _ => Err(Error::new_spanned(
            segment,
            format!("write both types, for example {example}"),
        )),
    }
}

fn generic_types(arguments: &PathArguments) -> Vec<&Type> {
    match arguments {
        PathArguments::AngleBracketed(arguments) => arguments
            .args
            .iter()
            .filter_map(|argument| match argument {
                GenericArgument::Type(ty) => Some(ty),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn implement_crud(
    name: &syn::Ident,
    driver: &TokenStream,
    entity: &Type,
    id: &Type,
) -> TokenStream {
    let operations = quote!(::scafra::data::__private::operations);
    let error = quote!(::scafra::data::DataError);
    let result = quote!(::core::result::Result);
    quote! {
        #[::scafra::data::async_trait]
        impl ::scafra::data::Crud<#entity, #id> for #name {
            async fn insert(&self, entity: #entity) -> #result<#entity, #error> {
                #operations::insert(&self.db, &entity).await
            }
            async fn find(&self, id: &#id) -> #result<::core::option::Option<#entity>, #error> {
                #operations::find::<#entity, #driver>(&self.db, id).await
            }
            async fn update(&self, entity: &#entity) -> #result<#entity, #error> {
                #operations::update(&self.db, entity).await
            }
            async fn delete(&self, id: &#id) -> #result<bool, #error> {
                #operations::delete::<#entity, #driver>(&self.db, id).await
            }
            async fn list(&self, page: ::scafra::data::Page) -> #result<::scafra::data::Slice<#entity>, #error> {
                #operations::list::<#entity, #driver>(&self.db, page).await
            }
            async fn find_many(&self, ids: &[#id]) -> #result<::std::vec::Vec<#entity>, #error> {
                #operations::find_many::<#entity, #driver>(&self.db, ids).await
            }
            async fn search(
                &self,
                search: &::scafra::data::Search<#entity>,
            ) -> #result<::scafra::data::Slice<#entity>, #error> {
                #operations::search::<#entity, #driver>(&self.db, search).await
            }
            async fn count(&self) -> #result<i64, #error> {
                #operations::count::<#entity, #driver>(&self.db).await
            }
        }
    }
}

fn implement_children(name: &syn::Ident, parent: &Type, child: &Type) -> TokenStream {
    quote! {
        #[::scafra::data::async_trait]
        impl ::scafra::data::ChildrenOf<#parent, #child> for #name {
            async fn children_of(
                &self,
                parents: &[#parent],
            ) -> ::core::result::Result<
                ::scafra::data::Children<<#parent as ::scafra::data::Entity>::Id, #child>,
                ::scafra::data::DataError,
            > {
                ::scafra::data::__private::children_of(&self.db, parents).await
            }
        }
    }
}

fn last_name(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) => path.path.segments.last(),
        _ => None,
    }
}

fn query_method(
    method: &TraitItemFn,
    Query { source, unchecked }: &Query,
    driver: &TokenStream,
    tables: &Tables,
) -> Result<TokenStream> {
    let signature = &method.sig;
    let fail = |message: String| Error::new_spanned(signature, message);
    if signature.asyncness.is_none()
        || !matches!(signature.inputs.first(), Some(FnArg::Receiver(_)))
    {
        return Err(fail(
            "a query method must be `async fn name(&self, ...)`".to_owned(),
        ));
    }
    let mut statement =
        Statement::parse(&source.value()).map_err(|message| Error::new_spanned(source, message))?;

    let mut arguments = Vec::new();
    let mut page = None;
    for argument in signature.inputs.iter().skip(1) {
        let FnArg::Typed(argument) = argument else {
            continue;
        };
        let Pat::Ident(name) = argument.pat.as_ref() else {
            return Err(Error::new_spanned(
                &argument.pat,
                "a query argument needs a plain name",
            ));
        };
        if last_name(&argument.ty).is_some_and(|segment| segment.ident == "Page") {
            page = Some(&name.ident);
        } else {
            arguments.push(&name.ident);
        }
    }
    if let Some(parameter) = statement
        .parameters
        .iter()
        .filter(|parameter| parameter.as_str() != "tenant")
        .find(|parameter| !arguments.iter().any(|argument| **argument == **parameter))
    {
        return Err(Error::new_spanned(
            source,
            format!("the query uses `:{parameter}`, but the method has no argument with that name"),
        ));
    }
    let bind = |names: &[String]| {
        let values = names.iter().map(|name| {
            if name == "tenant" && !arguments.iter().any(|argument| *argument == "tenant") {
                return quote!(::scafra::data::__private::current_tenant()?);
            }
            let name = format_ident!("{name}");
            quote!(&#name)
        });
        quote!(#(bindings.add(#values)?;)*)
    };
    let for_tenant = statement
        .parameters
        .iter()
        .any(|parameter| parameter == "tenant");
    let mut numbered = bind(&statement.parameters);
    let mut positional = bind(&statement.occurrences);
    if let Some(unused) = arguments.iter().find(|argument| {
        !statement
            .parameters
            .iter()
            .any(|name| ***argument == **name)
    }) {
        return Err(Error::new_spanned(
            unused,
            format!("the query does not use `:{unused}`"),
        ));
    }

    let columns = if *unchecked {
        None
    } else {
        tables
            .check_query(&statement.sql, &statement.positional)
            .map_err(|problem| Error::new_spanned(source, problem))?
    };

    let ReturnType::Type(_, returned) = &signature.output else {
        return Err(fail("a query method must return `Result<...>`".to_owned()));
    };
    let output = last_name(returned)
        .filter(|segment| segment.ident.to_string().ends_with("Result"))
        .and_then(|segment| generic_types(&segment.arguments).into_iter().next())
        .ok_or_else(|| fail("a query method must return `Result<...>`".to_owned()))?;
    let run = quote!(::scafra::data::__private);
    let inner = |segment: &syn::PathSegment| {
        generic_types(&segment.arguments)
            .into_iter()
            .next()
            .cloned()
            .ok_or_else(|| Error::new_spanned(segment, "write the type of the rows"))
    };
    let segment = last_name(output);
    let kind = segment.map(|segment| segment.ident.to_string());
    let is_bytes = matches!(segment, Some(segment) if quote!(#segment).to_string() == "Vec < u8 >");
    if page.is_some() != (kind.as_deref() == Some("Slice")) {
        return Err(fail(
            "a query with a `Page` argument returns `Slice<...>`, and the other way around"
                .to_owned(),
        ));
    }
    let mut row = output.clone();
    let call = match (kind.as_deref(), segment) {
        (Some("Slice"), Some(segment)) => {
            if !statement.contains("order") {
                return Err(Error::new_spanned(
                    source,
                    "add `order by`, otherwise the same row can be on two pages",
                ));
            }
            if statement.contains("limit") || statement.contains("offset") {
                return Err(Error::new_spanned(
                    source,
                    "leave out `limit` and `offset`; they come from the `Page` argument",
                ));
            }
            let next = statement.parameters.len() + 1;
            statement
                .sql
                .push_str(&format!("\nlimit ${next} offset ${}", next + 1));
            statement.positional.push_str("\nlimit ? offset ?");
            for bindings in [&mut numbered, &mut positional] {
                bindings.extend(quote! {
                    bindings.add(#page.limit() + 1)?;
                    bindings.add(#page.offset())?;
                });
            }
            row = inner(segment)?;
            quote!(::scafra::data::Slice::from_rows(#run::fetch_all::<#row, #driver>(&self.db, SQL.of::<#driver>(), bindings).await?, #page))
        }
        (Some("Vec"), Some(segment)) if !is_bytes => {
            row = inner(segment)?;
            quote!(#run::fetch_all::<#row, #driver>(&self.db, SQL.of::<#driver>(), bindings).await?)
        }
        (Some("Option"), Some(segment)) => {
            row = inner(segment)?;
            quote!(#run::fetch_optional::<#row, #driver>(&self.db, SQL.of::<#driver>(), bindings).await?)
        }
        (Some("u64"), _) => quote!(#run::execute(&self.db, SQL.of::<#driver>(), bindings).await?),
        _ if matches!(output, Type::Tuple(tuple) if tuple.elems.is_empty()) => {
            quote!({ #run::execute(&self.db, SQL.of::<#driver>(), bindings).await?; })
        }
        _ => {
            quote!(#run::fetch_scalar::<#output, #driver>(&self.db, SQL.of::<#driver>(), bindings).await?)
        }
    };
    let check = columns.map(|columns| {
        quote::quote_spanned! {source.span()=>
            const _: () = #run::require_columns(
                <#row as ::scafra::data::FromQuery<#driver>>::COLUMNS,
                &[#(#columns),*],
            );
        }
    });
    let has_rows = matches!(kind.as_deref(), Some("Slice" | "Vec" | "Option")) && !is_bytes;
    let for_whom = has_rows.then(|| {
        quote::quote_spanned! {source.span()=>
            const _: () = #run::require_tenant(
                <#row as ::scafra::data::FromQuery<#driver>>::TENANT,
                #for_tenant,
            );
        }
    });
    let (sql, with_marks) = (&statement.sql, &statement.positional);
    let attributes = &method.attrs;
    Ok(quote! {
        #(#attributes)*
        #signature {
            #check
            #for_whom
            const SQL: #run::Sql = #run::Sql {
                numbered: #sql,
                positional: #with_marks,
            };
            #[allow(unused_mut)]
            let mut bindings = #run::Bindings::<#driver>::default();
            if #run::Bindings::<#driver>::POSITIONAL {
                #positional
            } else {
                #numbered
            }
            ::core::result::Result::Ok(#call)
        }
    })
}
