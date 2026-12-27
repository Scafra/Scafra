//! `scafra generate resource --html`: a list, a form and what they do.

use std::fs;

use anyhow::{bail, Context, Result};

use super::{create_table, entity, imports, lines, write, Database, Field, Name};
use crate::{add, project::Project};

impl Field {
    fn label(&self) -> String {
        capital(&self.name.replace('_', " "))
    }

    /// What the test writes in the form.
    fn written(&self) -> &'static str {
        match self.kind.name {
            "i32" | "i64" => "1",
            "f64" => "1.5",
            "bool" => "true",
            "uuid" => "00000000-0000-0000-0000-000000000001",
            "date" => "2026-01-02",
            "datetime" => "2026-01-02T03:04:05Z",
            _ => "first",
        }
    }

    fn input(&self) -> String {
        let Self { name, .. } = self;
        let label = self.label();
        let required = if self.optional { "" } else { " required" };
        let error = format!("{{{{ form.error_text(\"{name}\") }}}}");
        match self.kind.name {
            // A box that is empty is not sent, so `false` is there before it.
            "bool" => format!(
                "<input type=\"hidden\" name=\"{name}\" value=\"false\">\n<label><input type=\"checkbox\" {{{{ form.choice(\"{name}\", \"true\") }}}}> {label}</label>\n{error}\n"
            ),
            "text" => format!(
                "<label for=\"{name}\">{label}</label>\n<textarea id=\"{name}\" rows=\"6\" {{{{ form.blank_field(\"{name}\") }}}}{required}>{{{{ form.text(\"{name}\") }}}}</textarea>\n{error}\n"
            ),
            kind => {
                let hint = match kind {
                    "i32" | "i64" => " type=\"number\" step=\"1\"",
                    "f64" => " type=\"number\" step=\"any\"",
                    "date" => " type=\"date\"",
                    "datetime" => " placeholder=\"2026-01-31T12:00:00Z\"",
                    _ => "",
                };
                format!(
                    "<label for=\"{name}\">{label}</label>\n<input id=\"{name}\"{hint} {{{{ form.field(\"{name}\") }}}}{required}>\n{error}\n"
                )
            }
        }
    }

    fn cell(&self) -> String {
        let name = &self.name;
        match (self.optional, self.kind.name) {
            (true, _) => format!(
                "<td>{{% if let Some(value) = item.{name} %}}{{{{ value }}}}{{% endif %}}</td>\n"
            ),
            (false, "bool") => {
                format!("<td>{{% if item.{name} %}}Yes{{% else %}}No{{% endif %}}</td>\n")
            }
            (false, _) => format!("<td>{{{{ item.{name} }}}}</td>\n"),
        }
    }

    /// The text of a value that exists.
    fn text(&self) -> String {
        let name = &self.name;
        if self.optional {
            format!("            (\"{name}\", self.{name}.as_ref().map(ToString::to_string).unwrap_or_default()),\n")
        } else {
            format!("            (\"{name}\", self.{name}.to_string()),\n")
        }
    }
}

pub(super) fn resource(mut project: Project, name: &str, fields: &[String]) -> Result<()> {
    let name = Name::of(name)?;
    let fields = Field::all(fields)?;
    let Some(first) = fields.first() else {
        bail!(
            "name at least one field: scafra generate resource {} name:string --html",
            name.snake
        );
    };
    let database = Database::of(&project)?;
    let templates = project.root().join("templates");
    let list = templates.join(format!("{}.html", name.many));
    let form = templates.join(format!("{}_form.html", name.snake));
    for file in [&list, &form] {
        if file.exists() {
            bail!("{} exists already; nothing was changed", file.display());
        }
    }
    if !project.has_library("scafra-views") {
        add::add(&project, &[add::Part::Views])?;
        project = Project::at(project.root())?;
    }
    super::add_field_features(&mut project, &fields)?;
    project.add_test_support()?;

    write(&project, &name.snake, &code(&name, &fields, first))?;
    let base = if templates.join("signed_in.html").exists() {
        "signed_in.html"
    } else {
        "base.html"
    };
    fs::create_dir_all(&templates).context("could not create templates")?;
    for (file, text) in [
        (&list, list_page(&name, &fields, base)),
        (&form, form_page(&name, &fields, base)),
    ] {
        fs::write(file, text).with_context(|| format!("could not write {}", file.display()))?;
        println!(
            "Created {}",
            file.strip_prefix(project.root()).unwrap_or(file).display()
        );
    }
    create_table(&project, &name.many, &fields, database)?;
    project.save_manifest()?;
    println!("Test it: cargo test {}", name.snake);
    Ok(())
}

fn list_page(name: &Name, fields: &[Field], base: &str) -> String {
    let path = name.many.replace('_', "-");
    let many = capital(&name.many.replace('_', " "));
    let Name { words, article, .. } = name;
    format!(
        "{{% extends \"{base}\" %}}
{{% block title %}}{many}{{% endblock %}}
{{% block main %}}
<h1>{many}</h1>
<p><a href=\"/{path}/new\">Add {article} {words}</a></p>
<table>
<thead>
<tr>
{heads}<th><span class=\"visually-hidden\">What to do</span></th>
</tr>
</thead>
<tbody>
{{% for item in page.items %}}
<tr>
{cells}<td>
<a href=\"/{path}/{{{{ item.id }}}}\">Change</a>
<form method=\"post\" action=\"/{path}/{{{{ item.id }}}}/remove\"><button class=\"link\">Remove</button></form>
</td>
</tr>
{{% else %}}
<tr><td colspan=\"{columns}\">There is nothing here yet.</td></tr>
{{% endfor %}}
</tbody>
</table>
<nav aria-label=\"Pages\">
{{% if page.page > 0 %}}<a href=\"/{path}?page={{{{ page.page - 1 }}}}\" rel=\"prev\">Before</a>{{% endif %}}
{{% if page.has_next %}}<a href=\"/{path}?page={{{{ page.page + 1 }}}}\" rel=\"next\">After</a>{{% endif %}}
</nav>
{{% endblock %}}
",
        heads = lines(fields, |field| format!("<th>{}</th>\n", field.label())),
        cells = lines(fields, Field::cell),
        columns = fields.len() + 1,
    )
}

fn form_page(name: &Name, fields: &[Field], base: &str) -> String {
    let path = name.many.replace('_', "-");
    let words = capital(&name.words);
    format!(
        "{{% extends \"{base}\" %}}
{{% block title %}}{words}{{% endblock %}}
{{% block main %}}
<h1>{words}</h1>
<form method=\"post\" action=\"{{{{ action }}}}\">
{{{{ form.error_text(\"\") }}}}
{inputs}<button>Save</button>
<a href=\"/{path}\">Cancel</a>
</form>
{{% endblock %}}
",
        inputs = lines(fields, Field::input),
    )
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_ascii_uppercase().to_string() + letters.as_str()
    })
}

fn code(name: &Name, fields: &[Field], first: &Field) -> String {
    let Name {
        snake,
        pascal,
        many,
        many_pascal,
        words,
        article,
    } = name;
    // The first text that the page shows as it was written.
    let shown = fields.iter().find(|field| field.kind.rust == "String");
    let (sign, value) = match shown {
        Some(_) => ("first", "<b>first"),
        None => (first.written(), first.written()),
    };
    format!(
        r#"use askama::Template;
{imports}use scafra::web::axum::response::Redirect;
use scafra_views::{{Submitted, View}};
use serde::Deserialize;

{entity}
impl {pascal} {{
    /// What the form shows when it is changed.
    fn fields(&self) -> [(&'static str, String); {count}] {{
        [
{texts}        ]
    }}
}}

/// `Crud` gives insert, find, get, update, delete, list and count.
#[repository]
pub trait {many_pascal}: Crud<{pascal}, i64> {{}}

/// The fields of the form.
#[derive(Deserialize, Validate)]
pub struct {pascal}Form {{
{input_fields}}}

impl {pascal}Form {{
    fn into_{snake}(self, id: i64) -> {pascal} {{
        {pascal} {{
            id,
{moves}        }}
    }}
}}

#[derive(Template)]
#[template(path = "{many}.html")]
struct ListPage {{
    page: Slice<{pascal}>,
}}

#[derive(Template)]
#[template(path = "{snake}_form.html")]
struct FormPage {{
    action: String,
    form: Submitted<{pascal}Form>,
}}

#[get("/{path}")]
async fn list({many}: Arc<dyn {many_pascal}>, Query(page): Query<Page>) -> Result<View<ListPage>> {{
    let page = {many}.list(page).await?;
    Ok(View(ListPage {{ page }}))
}}

#[get("/{path}/new")]
async fn new() -> View<FormPage> {{
    View(FormPage {{
        action: "/{path}".to_owned(),
        form: Submitted::empty(),
    }})
}}

/// Adds {article} {words}, or shows the form again with the mistakes.
#[post("/{path}")]
async fn add({many}: Arc<dyn {many_pascal}>, form: Submitted<{pascal}Form>) -> Result<Response> {{
    match form.accept() {{
        Ok(input) => {{
            {many}.insert(input.into_{snake}(0)).await?;
            Ok(Redirect::to("/{path}").into_response())
        }}
        Err(form) => {{
            let action = "/{path}".to_owned();
            Ok(View(FormPage {{ action, form }}).invalid())
        }}
    }}
}}

#[get("/{path}/{{id}}")]
async fn show({many}: Arc<dyn {many_pascal}>, Path(id): Path<i64>) -> Result<View<FormPage>> {{
    let {snake} = {many}.get(&id).await?;
    Ok(View(FormPage {{
        action: format!("/{path}/{{id}}"),
        form: Submitted::with({snake}.fields()),
    }}))
}}

/// Changes {article} {words}.
#[post("/{path}/{{id}}")]
async fn change(
    {many}: Arc<dyn {many_pascal}>,
    Path(id): Path<i64>,
    form: Submitted<{pascal}Form>,
) -> Result<Response> {{
    match form.accept() {{
        Ok(input) => {{
            {many}.update(&input.into_{snake}(id)).await?;
            Ok(Redirect::to("/{path}").into_response())
        }}
        Err(form) => {{
            let action = format!("/{path}/{{id}}");
            Ok(View(FormPage {{ action, form }}).invalid())
        }}
    }}
}}

/// Removes {article} {words}.
#[post("/{path}/{{id}}/remove")]
async fn remove({many}: Arc<dyn {many_pascal}>, Path(id): Path<i64>) -> Result<Redirect> {{
    if {many}.delete(&id).await? {{
        Ok(Redirect::to("/{path}"))
    }} else {{
        Err(DataError::NotFound.into())
    }}
}}

#[cfg(test)]
mod tests {{
    use scafra::test::TestApp;

    /// Runs in a database of its own.
    #[scafra::test]
    async fn {article}_{snake}_is_added_changed_and_removed(app: TestApp) {{
        let ada = app.as_user("ada");
        let fields = [{samples}];

        let wrong = ada.post("/{path}").form(&[("{wrong}", "")]).await;
        wrong.assert_status(422);
        let added = ada.post("/{path}").form(&fields).await;
        added.assert_status(303);
        let page = ada.get("/{path}").await.assert_status(200).text();
        assert!(page.contains({sign:?}), "{{page}}");
        // Text from people is never read as HTML.
        assert!(!page.contains("<b>"), "{{page}}");
        assert!(page.contains("/{path}/1/remove"), "{{page}}");

        ada.get("/{path}/new").await.assert_status(200);
        let form = ada.get("/{path}/1").await.assert_status(200).text();
        assert!(form.contains({sign:?}), "{{form}}");
        let changed = ada.post("/{path}/1").form(&fields).await;
        changed.assert_status(303);
        ada.post("/{path}/1/remove").await.assert_status(303);
        ada.get("/{path}/1").await.assert_status(404);
    }}
}}
"#,
        imports = imports(fields),
        entity = entity(name, fields, false, false),
        count = fields.len(),
        texts = lines(fields, Field::text),
        input_fields = lines(fields, |field| {
            let rule = field
                .kind
                .validate
                .map(|rule| format!("    #[validate({rule})]\n"));
            format!(
                "{}    pub {}: {},\n",
                rule.unwrap_or_default(),
                field.name,
                field.rust()
            )
        }),
        moves = lines(fields, |field| format!(
            "            {0}: self.{0},\n",
            field.name
        )),
        path = many.replace('_', "-"),
        wrong = fields
            .iter()
            .find(|field| !field.optional && field.kind.name != "bool")
            .map_or("none", |field| &*field.name),
        samples = fields
            .iter()
            .map(|field| {
                let is_shown = shown.is_some_and(|shown| shown.name == field.name);
                let value = if is_shown { value } else { field.written() };
                format!("(\"{}\", {value:?})", field.name)
            })
            .collect::<Vec<_>>()
            .join(", "),
    )
}
