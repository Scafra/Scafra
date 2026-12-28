//! The migrations that entities and queries are compared with.

use std::path::PathBuf;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{Error, Result};

/// The tables of one directory with migrations. Without migrations, or without
/// the `sql` feature, everything is accepted.
#[derive(Default)]
pub(crate) struct Tables {
    #[cfg(feature = "sql")]
    schema: Option<crate::schema::Schema>,
    files: Vec<String>,
}

impl Tables {
    pub(crate) fn read(directory: Option<&syn::LitStr>) -> Result<Self> {
        let span = directory.map_or_else(Span::call_site, syn::LitStr::span);
        let Some(root) = std::env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
            return Ok(Self::default());
        };
        let path = root.join(directory.map_or_else(|| "migrations".to_owned(), syn::LitStr::value));
        // Names of files are checked by `#[scafra::main]`, with a better place
        // for the message.
        let files = match scafra_build::migration_files(&path) {
            Ok(files) => files,
            Err(_) if directory.is_none() => return Ok(Self::default()),
            Err(error) => return Err(Error::new(span, error)),
        };
        if files.is_empty() && directory.is_some() {
            let message = scafra_build::with_code(
                "SCF0307",
                format!("no SQL files were found in `{}`", path.display()),
            );
            return Err(Error::new(span, message));
        }
        Ok(Self {
            #[cfg(feature = "sql")]
            schema: crate::schema::Schema::read(&files)
                .map_err(|error| Error::new(span, scafra_build::with_code("SCF0307", error)))?,
            files: files.into_iter().map(|(_, _, path)| path).collect(),
        })
    }

    /// Makes the compiler look at the code again when a migration changes.
    pub(crate) fn track(&self) -> TokenStream {
        let files = &self.files;
        quote!(#(const _: &str = ::core::include_str!(#files);)*)
    }

    #[allow(unused_variables, clippy::unused_self)]
    pub(crate) fn check_table<'a>(
        &self,
        table: &str,
        columns: impl Iterator<Item = &'a str>,
    ) -> std::result::Result<(), String> {
        #[cfg(feature = "sql")]
        if let Some(schema) = &self.schema {
            return schema.check_table(table, columns);
        }
        Ok(())
    }

    /// The migrations make the column, and nothing in them fills it when an
    /// insert leaves it out. `false` when that is not certain.
    #[allow(unused_variables, clippy::unused_self)]
    pub(crate) fn is_unfilled(&self, table: &str, column: &str) -> bool {
        #[cfg(feature = "sql")]
        if let Some(schema) = &self.schema {
            return schema.is_unfilled(table, column);
        }
        false
    }

    /// Returns the names of the columns in the answer, when they are known.
    #[allow(unused_variables, clippy::unused_self)]
    pub(crate) fn check_query(
        &self,
        numbered: &str,
        positional: &str,
    ) -> std::result::Result<Option<Vec<String>>, String> {
        #[cfg(feature = "sql")]
        if let Some(schema) = &self.schema {
            return schema.check_query(numbered, positional);
        }
        Ok(None)
    }
}
