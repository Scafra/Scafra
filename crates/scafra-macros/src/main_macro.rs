use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use scafra_build::CfgAnswers;
use std::{collections::BTreeMap, env, fs, path::PathBuf};
use syn::{
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
    Error, Expr, ItemFn, LitStr, Path, Result, ReturnType, Token,
};

/// Options of `#[scafra::main]`.
#[derive(Default)]
pub(crate) struct MainOptions {
    config_loader: Option<Path>,
    layer: Option<Path>,
    /// Libraries that export components with `scafra::module!()`.
    pub(crate) modules: Vec<Path>,
    worker: bool,
    /// A worker that a person runs in a terminal.
    tool: bool,
}

const EXPECTED: &str =
    "unknown scafra::main option; expected config_loader, layer, modules(...), worker or cli";

impl Parse for MainOptions {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let mut options = Self::default();
        while !input.is_empty() {
            let key: syn::Ident = input.parse()?;
            if key == "worker" {
                options.worker = true;
            } else if key == "cli" {
                options.worker = true;
                options.tool = true;
            } else if key == "modules" {
                let content;
                syn::parenthesized!(content in input);
                options
                    .modules
                    .extend(Punctuated::<Path, Token![,]>::parse_terminated(&content)?);
            } else if key == "config_loader" || key == "layer" {
                let slot = if key == "layer" {
                    &mut options.layer
                } else {
                    &mut options.config_loader
                };
                if slot.is_some() {
                    return Err(Error::new_spanned(&key, format!("duplicate {key} option")));
                }
                input.parse::<Token![=]>()?;
                match input.parse::<Expr>()? {
                    Expr::Path(value) if value.qself.is_none() => *slot = Some(value.path),
                    value => {
                        return Err(Error::new_spanned(
                            value,
                            format!("{key} requires a function path, such as crate::configure"),
                        ))
                    }
                }
            } else {
                return Err(Error::new_spanned(key, EXPECTED));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(options)
    }
}

#[derive(Default)]
struct ModuleTree {
    files: BTreeMap<String, PathBuf>,
    children: BTreeMap<String, ModuleTree>,
}

pub(crate) fn expand_main(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    let options = syn::parse2::<MainOptions>(attr.clone())?;
    let attr = with_libraries(attr, &options)?;
    let options = syn::parse2::<MainOptions>(attr.clone())?;
    let input = syn::parse2::<ItemFn>(item)?;
    let root_file = root_file();
    let predicates = scafra_build::cfg_predicates(&root_file, &manifest_dir()?).unwrap_or_default();
    let file = LitStr::new(&root_file.display().to_string(), Span::call_site());
    if !predicates.is_empty() {
        return ask_compiler(&predicates, quote!(main { #attr } { #file } { #input }));
    }
    if options.modules.is_empty() {
        return expand_with(input, options, Vec::new(), root_file, CfgAnswers::new());
    }
    // Each library adds its component list and passes the rest on.
    Ok(quote!(
        ::scafra::__scafra_compose! { {} {} { #attr } { #file } { #input } }
    ))
}

/// Adds the dependencies with `scafra::module!()` that `modules(...)` does not
/// name.
fn with_libraries(attr: TokenStream, options: &MainOptions) -> Result<TokenStream> {
    let named = options
        .modules
        .iter()
        .filter_map(|path| path.segments.last())
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>();
    let found = scafra_build::library_modules(&manifest_dir()?)
        .into_iter()
        .filter(|name| !named.contains(name))
        .map(|name| format_ident!("{name}"))
        .collect::<Vec<_>>();
    Ok(if found.is_empty() {
        attr
    } else if attr.is_empty() {
        quote!(modules(#(::#found),*))
    } else {
        quote!(modules(#(::#found),*), #attr)
    })
}

/// Only the compiler knows which `#[cfg(...)]` hold. It removes variants of
/// this enum before the derive macro reads them.
fn ask_compiler(predicates: &[String], passed_on: TokenStream) -> Result<TokenStream> {
    let variants = predicates
        .iter()
        .enumerate()
        .map(|(index, predicate)| {
            let predicate = predicate.parse::<TokenStream>().map_err(failure)?;
            let name = format_ident!("C{index}");
            Ok(quote!(#[cfg(#predicate)] #name,))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(quote! {
        #[doc(hidden)]
        #[allow(dead_code)]
        #[derive(::scafra::__ScafraConditions)]
        #[__scafra(#passed_on)]
        enum __ScafraConditions { Always, #(#variants)* }
    })
}

/// Continues `main` or `module!()` with the answers.
pub(crate) fn expand_conditions(input: syn::DeriveInput) -> Result<TokenStream> {
    let syn::Data::Enum(data) = &input.data else {
        return Err(failure("expected an enum"));
    };
    let selected = data
        .variants
        .iter()
        .map(|variant| variant.ident.to_string())
        .collect::<Vec<_>>();
    let passed_on = input
        .attrs
        .iter()
        .find(|attribute| attribute.path().is_ident("__scafra"))
        .ok_or_else(|| failure("the component list is missing"))?;
    let answers = |predicates: Vec<String>| {
        predicates
            .into_iter()
            .enumerate()
            .map(|(index, predicate)| (predicate, selected.contains(&format!("C{index}"))))
            .collect::<CfgAnswers>()
    };
    passed_on.parse_args_with(|input: ParseStream<'_>| {
        let kind: syn::Ident = input.parse()?;
        if kind == "module" {
            let predicates = scafra_build::cfg_predicates(
                &manifest_dir()?.join("src/lib.rs"),
                &manifest_dir()?,
            )
            .map_err(failure)?;
            let fits = input.parse::<LitStr>()?.value();
            let fits = Some(fits.as_str()).filter(|fits| !fits.is_empty());
            return write_module(fits, &answers(predicates));
        }
        let (options, root_file, item);
        syn::braced!(options in input);
        syn::braced!(root_file in input);
        syn::braced!(item in input);
        let attr: TokenStream = options.parse()?;
        let file: LitStr = root_file.parse()?;
        let item: ItemFn = item.parse()?;
        let options = syn::parse2::<MainOptions>(attr.clone())?;
        let root = PathBuf::from(file.value());
        let answers = answers(
            scafra_build::cfg_predicates(&root, &manifest_dir()?).map_err(failure)?,
        );
        if options.modules.is_empty() {
            return expand_with(item, options, Vec::new(), root, answers);
        }
        let (predicates, values): (Vec<_>, Vec<_>) = answers.into_iter().unzip();
        Ok(quote!(
            ::scafra::__scafra_compose! { {} { #(#predicates #values)* } { #attr } { #file } { #item } }
        ))
    })
}

struct Compose {
    manifests: Vec<LitStr>,
    cfg: TokenStream,
    options: TokenStream,
    root_file: LitStr,
    item: ItemFn,
}

impl Parse for Compose {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        let (manifests, cfg, options, root_file, item);
        syn::braced!(manifests in input);
        syn::braced!(cfg in input);
        syn::braced!(options in input);
        syn::braced!(root_file in input);
        syn::braced!(item in input);
        let mut texts = Vec::new();
        while !manifests.is_empty() {
            texts.push(manifests.parse()?);
        }
        Ok(Self {
            manifests: texts,
            cfg: cfg.parse()?,
            options: options.parse()?,
            root_file: root_file.parse()?,
            item: item.parse()?,
        })
    }
}

/// Asks the next library for its components, or writes the application when
/// every library has answered.
pub(crate) fn expand_compose(input: TokenStream) -> Result<TokenStream> {
    let Compose {
        manifests,
        cfg,
        options: attr,
        root_file,
        item,
    } = syn::parse2(input)?;
    let options = syn::parse2::<MainOptions>(attr.clone())?;
    if let Some(library) = options.modules.get(manifests.len()) {
        return Ok(quote! {
            #library::__scafra_module! { { #(#manifests)* } { #cfg } { #attr } { #root_file } { #item } }
        });
    }
    let manifests = manifests.iter().map(LitStr::value).collect();
    let cfg = syn::parse::Parser::parse2(
        |input: ParseStream<'_>| {
            let mut answers = CfgAnswers::new();
            while !input.is_empty() {
                let predicate: LitStr = input.parse()?;
                let value: syn::LitBool = input.parse()?;
                answers.insert(predicate.value(), value.value);
            }
            Ok(answers)
        },
        cfg,
    )?;
    expand_with(
        item,
        options,
        manifests,
        PathBuf::from(root_file.value()),
        cfg,
    )
}

/// `scafra::migrations!("migrations/reporting")`.
pub(crate) fn expand_migrations(input: TokenStream) -> Result<TokenStream> {
    let directory = syn::parse2::<syn::LitStr>(input)?;
    let path = manifest_dir()?.join(directory.value());
    let files = scafra_build::migration_files(&path)
        .map_err(|error| Error::new_spanned(&directory, error))?;
    if files.is_empty() {
        return Err(Error::new_spanned(
            &directory,
            format!("no SQL files were found in `{}`", path.display()),
        ));
    }
    let files = files.iter().map(|(version, description, path)| {
        quote!((#version, #description, ::core::include_str!(#path)))
    });
    Ok(quote!(::scafra::data::Migrations::new(&[#(#files),*])))
}

/// `scafra::module!();` in the `lib.rs` of a library.
pub(crate) fn expand_module(input: TokenStream) -> Result<TokenStream> {
    let fits = syn::parse2::<Fits>(input)?.0;
    let directory = manifest_dir()?;
    let predicates =
        scafra_build::cfg_predicates(&directory.join("src/lib.rs"), &directory).unwrap_or_default();
    if predicates.is_empty() {
        return write_module(fits.as_deref(), &CfgAnswers::new());
    }
    let fits = fits.unwrap_or_default();
    ask_compiler(&predicates, quote!(module #fits))
}

/// `scafra::module!(scafra = ">=2.1, <3")`.
struct Fits(Option<String>);

impl Parse for Fits {
    fn parse(input: ParseStream<'_>) -> Result<Self> {
        if input.is_empty() {
            return Ok(Self(None));
        }
        let key: syn::Ident = input.parse()?;
        if key != "scafra" {
            return Err(Error::new(
                key.span(),
                "expected the versions that fit, as in `module!(scafra = \">=2.1, <3\")`",
            ));
        }
        input.parse::<syn::Token![=]>()?;
        let versions: LitStr = input.parse()?;
        input.parse::<Option<syn::Token![,]>>()?;
        if !input.is_empty() {
            return Err(input.error("nothing is expected here"));
        }
        Ok(Self(Some(versions.value())))
    }
}

fn write_module(fits: Option<&str>, cfg: &CfgAnswers) -> Result<TokenStream> {
    let crate_name =
        env::var("CARGO_CRATE_NAME").map_err(|_| failure("CARGO_CRATE_NAME is not set"))?;
    let directory = manifest_dir()?;
    let text = with_source_lines(|| {
        scafra_build::render_library_module(directory, &crate_name, fits, cfg)
    })
    .map_err(failure)?
    .map_err(|errors| failure(errors.join("\n")))?;
    Ok(quote! {
        #[doc(hidden)]
        #[macro_export]
        macro_rules! __scafra_module {
            ({ $($manifests:tt)* } $($rest:tt)*) => {
                ::scafra::__scafra_compose! { { $($manifests)* #text } $($rest)* }
            };
        }
    })
}

/// Files that the compiler has not passed to the macro have no line numbers in
/// its own token type. The one in `proc_macro2` counts them.
fn with_source_lines<T>(work: impl FnOnce() -> T) -> T {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            proc_macro2::fallback::unforce();
        }
    }
    let _restore = Restore;
    proc_macro2::fallback::force();
    work()
}

fn failure(message: impl std::fmt::Display) -> Error {
    Error::new(Span::call_site(), message)
}

fn manifest_dir() -> Result<PathBuf> {
    env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| failure("CARGO_MANIFEST_DIR is not set"))
}

/// The file with `main`. It is `src/main.rs`, except for `src/bin/*.rs`.
fn root_file() -> PathBuf {
    let default = manifest_dir().unwrap_or_default().join("src/main.rs");
    if !proc_macro::is_available() {
        return default;
    }
    proc_macro::Span::call_site()
        .local_file()
        .and_then(|file| file.canonicalize().ok())
        .map(
            |file| match file.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
                // How Windows writes it, and Cargo does not.
                Some(plain) => PathBuf::from(plain),
                None => file,
            },
        )
        .unwrap_or(default)
}

fn expand_with(
    input: ItemFn,
    options: MainOptions,
    modules: Vec<String>,
    root_file: PathBuf,
    cfg: CfgAnswers,
) -> Result<TokenStream> {
    if input.sig.ident != "main" {
        return Err(Error::new_spanned(
            &input.sig.ident,
            "scafra::main must be applied to a function named 'main'",
        ));
    }
    if input.sig.asyncness.is_none() {
        return Err(Error::new_spanned(
            input.sig.fn_token,
            "scafra::main requires an async function",
        ));
    }
    if !options.worker {
        if !input.sig.inputs.is_empty() {
            return Err(Error::new_spanned(
                &input.sig.inputs,
                "scafra::main does not accept function arguments; use `#[on_start]` for work before the server starts, or `#[scafra::main(worker)]` or `#[scafra::main(cli)]` for a program without a server",
            ));
        }
        if !matches!(input.sig.output, ReturnType::Default) {
            return Err(Error::new_spanned(
                &input.sig.output,
                "scafra::main currently requires no explicit return type",
            ));
        }
    }
    if options.worker && options.layer.is_some() {
        return Err(failure(
            "`layer` belongs to a web application, not a worker",
        ));
    }
    let loader = match &options.config_loader {
        Some(path) => quote!(#path()),
        None => quote!(::scafra::ConfigLoader::new()),
    };
    let layer = options.layer.map(|path| {
        // The graph is a module below the crate root.
        let path = quote!(#path).to_string().replace(' ', "");
        if path.starts_with("crate::") || path.starts_with("::") {
            path
        } else {
            format!("super::{path}")
        }
    });
    let module_tree = discover_modules()?;
    let source = scafra_build::ApplicationSource {
        manifest_dir: manifest_dir()?,
        root_file,
        modules,
        worker: options.worker,
        layer,
        cfg,
    };
    let graph = with_source_lines(|| scafra_build::render_application(&source)).map_err(failure)?;
    let expand = show_generated_code(&graph)?;
    let graph = graph
        .parse::<TokenStream>()
        .map_err(|error| failure(format!("could not render Scafra dependency graph: {error}")))?;
    let graph = quote!(#expand #graph);

    if options.worker {
        return expand_worker(input, loader, module_tree, graph, options.tool);
    }
    let ItemFn {
        attrs, vis, block, ..
    } = input;
    Ok(quote! {
        ::scafra::__scafra_require_web! {
        #module_tree
        #graph

        #(#attrs)*
        #vis fn main() {
            ::scafra::__private::launch(
                &__scafra_graph::PROGRAM,
                async {
                    #block
                    #loader
                },
                |context| __scafra_graph::boot(context, __scafra_graph::Overrides::default()),
            )
        }
        }
    })
}

/// `scafra expand` reads the code from a file it names in the environment.
/// Reading the variable in the program makes Cargo expand it again.
fn show_generated_code(source: &str) -> Result<TokenStream> {
    if let Some(file) = env::var_os("SCAFRA_EXPAND").filter(|_| proc_macro::is_available()) {
        fs::write(&file, source).map_err(|error| {
            failure(format!(
                "could not write the file in SCAFRA_EXPAND: {error}"
            ))
        })?;
    }
    Ok(quote!(
        const _: ::core::option::Option<&str> = ::core::option_env!("SCAFRA_EXPAND");
    ))
}

fn expand_worker(
    mut input: ItemFn,
    loader: TokenStream,
    module_tree: TokenStream,
    graph: TokenStream,
    tool: bool,
) -> Result<TokenStream> {
    let kind = if tool { quote!(Tool) } else { quote!(Worker) };
    let qualifiers = crate::parse::take_argument_qualifiers(&mut input.sig)?;
    let attrs = std::mem::take(&mut input.attrs);
    let vis = std::mem::replace(&mut input.vis, syn::Visibility::Inherited);
    input.sig.ident = format_ident!("__scafra_worker");
    let arguments = (0..input.sig.inputs.len())
        .map(|index| format_ident!("argument_{index}"))
        .collect::<Vec<_>>();
    Ok(quote! {
        ::scafra::__scafra_require_worker! {
        #module_tree
        #graph
        #qualifiers
        #input

        #(#attrs)*
        #vis fn main() {
            ::scafra::__private::launch_worker(
                &__scafra_graph::PROGRAM,
                ::scafra::__private::Kind::#kind,
                async { #loader },
                |context| async move {
                    __scafra_graph::boot_worker(&context, __scafra_graph::Overrides::default()).await
                },
                |(#(#arguments,)*)| async move {
                    ::scafra::core::__private::HookOutput::into_hook_result(
                        __scafra_worker(#(#arguments),*).await,
                    )
                },
            )
        }
        }
    })
}

fn discover_modules() -> Result<TokenStream> {
    let manifest = env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
        Error::new(
            proc_macro2::Span::call_site(),
            "CARGO_MANIFEST_DIR is not set",
        )
    })?;
    let root = PathBuf::from(&manifest).join("src/main");
    if !root.exists() {
        return Ok(TokenStream::new());
    }
    let mut tree = ModuleTree::default();
    collect_modules(&root, &mut tree)?;
    render_modules(&tree)
}

fn collect_modules(directory: &std::path::Path, tree: &mut ModuleTree) -> Result<()> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| Error::new(proc_macro2::Span::call_site(), error.to_string()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| Error::new(proc_macro2::Span::call_site(), error.to_string()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| Error::new(proc_macro2::Span::call_site(), error.to_string()))?;
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            let own = path.join("mod.rs");
            if own.is_file() {
                // The developer wrote the module, and declares what is in it.
                tree.files.insert(sanitize_ident(&name), own);
            } else if !name.starts_with('.') && name != "target" {
                collect_modules(&path, tree.children.entry(name).or_default())?;
            }
        } else if file_type.is_file()
            && path.extension().and_then(|value| value.to_str()) == Some("rs")
        {
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            if !matches!(stem, "main" | "lib" | "mod") {
                let module = sanitize_ident(stem);
                if tree.files.insert(module, path).is_some() {
                    return Err(Error::new(
                        proc_macro2::Span::call_site(),
                        "duplicate Scafra module name",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn render_modules(tree: &ModuleTree) -> Result<TokenStream> {
    let mut output = TokenStream::new();
    for (module, path) in &tree.files {
        let ident = format_ident!("{module}");
        let path = LitStr::new(&path.display().to_string(), proc_macro2::Span::call_site());
        output.extend(quote! { #[path = #path] pub mod #ident; });
    }
    for (module, child) in &tree.children {
        let ident = format_ident!("{}", sanitize_ident(module));
        let nested = render_modules(child)?;
        output.extend(quote! { pub mod #ident { #nested } });
    }
    Ok(output)
}

fn sanitize_ident(value: &str) -> String {
    let mut result = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if result.is_empty() {
        result.push('_');
    }
    if result
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        result.insert(0, '_');
    }
    result
}
