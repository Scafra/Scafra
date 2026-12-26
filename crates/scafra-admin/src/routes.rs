//! The addresses below `/admin`.

use scafra::{
    data::{FieldRole, Page},
    extension::Extension,
    prelude::*,
    web::{
        axum::{
            body::Bytes,
            http::{header, Uri},
            response::Redirect,
        },
        written,
    },
    FieldErrors,
};
use scafra_session::origin::{source, Source};
use scafra_views::{Template, View};
use serde_json::{Map, Value};

use crate::{
    form::{self, Field, Kind},
    pages::{
        self, Card, Cell, Column, Delete, Filter, Frame, Home, Input, Line, Link, List, Notice,
        ReportPage, RowPage,
    },
    resource::{seen, words, About, AdminError, Row, Table},
    Admin, AdminSettings,
};

/// Rows on a page.
const SIZE: u32 = 50;
/// Letters of a value in a list.
const SHORT: usize = 120;

type Form = Vec<(String, String)>;

/// The pages below `/admin`.
#[controller("/admin", authenticated)]
pub struct AdminRoutes {
    admin: Admin,
    settings: Settings<AdminSettings>,
    extension: Extension,
    audit: Audit,
}

/// What a person may do with a resource.
#[derive(Clone, Copy)]
struct May {
    see: bool,
    edit: bool,
    delete: bool,
}

#[routes]
impl AdminRoutes {
    #[get("/")]
    async fn home(&self, user: CurrentUser) -> Result<Response> {
        let frame = self.frame(&user, "/admin")?;
        let mut counts = Vec::new();
        let mut notice = None;
        for table in &self.admin.0 {
            let about = table.about();
            if !self.may(&user, about).see {
                continue;
            }
            match table.count().await {
                Ok(count) => counts.push(Card {
                    title: about.title.clone(),
                    address: format!("/admin/{}", about.name),
                    count,
                }),
                Err(error) => notice = Some(explain(error).1),
            }
        }
        page(Home {
            frame,
            heading: "Overview".to_owned(),
            notice,
            counts,
        })
    }

    #[get("/style.css")]
    async fn style(&self) -> Response {
        let style = include_str!("../templates/style.css");
        written(StatusCode::OK, "text/css; charset=utf-8", style)
    }

    #[get("/-/{report}")]
    async fn report(&self, user: CurrentUser, Path(name): Path<String>) -> Result<Response> {
        self.show_report(&user, &name, None).await
    }

    #[post("/-/{report}/{action}")]
    async fn act_on_report(
        &self,
        user: CurrentUser,
        headers: HeaderMap,
        uri: Uri,
        Path((name, action)): Path<(String, String)>,
        body: Bytes,
    ) -> Result<Response> {
        let form = own_form(&headers, &uri, &body)?;
        let report = self.known_report(&user, &name)?;
        if !user.has_role(&self.settings.role) {
            return Err(AppError::Forbidden);
        }
        let mut actions = report.actions().iter();
        let action = actions
            .find(|known| known.name() == action)
            .ok_or(AppError::NotFound)?;
        let input = form
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect::<Map<_, _>>();
        let done = action.run(Value::Object(input)).await;
        let detail = form.iter().map(|(name, value)| format!("{name}={value}"));
        self.record(
            "admin_action",
            format!("{name}/{}", action.name()),
            detail.collect::<Vec<_>>().join(", "),
        )
        .await;
        let notice = match done {
            Ok(_) => good(format!("{}: done", action.title())),
            Err(problem) => bad(format!("{}: {problem}", action.title())),
        };
        self.show_report(&user, &name, Some(notice)).await
    }

    #[get("/{resource}")]
    async fn list(
        &self,
        user: CurrentUser,
        Path(name): Path<String>,
        uri: Uri,
    ) -> Result<Response> {
        let (table, may) = self.table(&user, &name)?;
        let about = table.about();
        let query = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect::<Form>();
        let get = |wanted: &str| {
            let mut found = query.iter().filter(|(name, _)| name == wanted);
            found.next().map_or("", |(_, value)| value.as_str())
        };
        let number = get("page").parse::<u32>().unwrap_or(0).min(1_000_000);
        let searchable = table.search();
        // A field that is not shown cannot be guessed through a search either.
        let allowed = |(name, value): &&(String, String)| match name.as_str() {
            "page" | "size" => false,
            "sort" => value
                .split(',')
                .all(|name| searchable.contains(&name.trim().trim_start_matches('-'))),
            name => searchable.contains(&name.split('.').next().unwrap_or_default()),
        };
        let chosen = query.iter().filter(allowed).cloned().collect::<Form>();
        let (rows, more, notice) = match table.list(&chosen, Page::new(number, SIZE)).await {
            Ok((rows, more)) => (rows, more, message(get("done"))),
            Err(error) => (Vec::new(), false, Some(explain(error).1)),
        };
        let columns = columns(&**table);
        let address = |page: u32| {
            let mut query = form_urlencoded::Serializer::new(String::new());
            query.extend_pairs(&chosen);
            if page > 0 {
                query.append_pair("page", &page.to_string());
            }
            format!("/admin/{name}?{}", query.finish())
        };
        let fields = table.fields();
        let filters = searchable.iter().filter_map(|wanted| {
            let field = fields.iter().find(|field| field.name == *wanted)?;
            let (name, choices) = match &field.kind {
                Kind::Choice(choices) => (field.name.clone(), choices.clone()),
                Kind::Switch => (
                    field.name.clone(),
                    vec!["true".to_owned(), "false".to_owned()],
                ),
                Kind::Text { example: "", .. } => (format!("{}.contains", field.name), Vec::new()),
                _ => (field.name.clone(), Vec::new()),
            };
            Some(Filter {
                value: get(&name).to_owned(),
                title: field.title.clone(),
                name,
                choices,
            })
        });
        let sort = get("sort");
        let heads = columns.iter().map(|field| {
            let is_ascending = sort == field.name;
            let is_descending = sort.strip_prefix('-') == Some(&field.name);
            let address = searchable.contains(&field.name.as_str()).then(|| {
                let mut query = form_urlencoded::Serializer::new(String::new());
                query.extend_pairs(chosen.iter().filter(|(name, _)| name != "sort"));
                let direction = if is_ascending { "-" } else { "" };
                query.append_pair("sort", &format!("{direction}{}", field.name));
                format!("/admin/{name}?{}", query.finish())
            });
            Column {
                title: field.title.clone(),
                address,
                mark: match (is_ascending, is_descending) {
                    (true, _) => " ▲",
                    (_, true) => " ▼",
                    _ => "",
                },
            }
        });
        let lines = rows.iter().map(|row| {
            let id = form::text(&row[about.id]);
            let cells = columns
                .iter()
                .map(|field| self.cell(&user, field, row, SHORT));
            Line {
                address: row_address(&name, &id),
                cells: cells.collect(),
                id,
            }
        });
        page(List {
            frame: self.frame(&user, &format!("/admin/{name}"))?,
            heading: about.title.clone(),
            notice,
            new_address: (may.edit && about.can_create).then(|| format!("/admin/{name}/new")),
            filters: filters.collect(),
            sort: sort.to_owned(),
            columns: heads.collect(),
            rows: lines.collect(),
            previous: (number > 0).then(|| address(number - 1)),
            next: more.then(|| address(number + 1)),
        })
    }

    #[get("/{resource}/new")]
    async fn begin(&self, user: CurrentUser, Path(name): Path<String>) -> Result<Response> {
        let table = self.creates(&user, &name)?;
        let empty = table.fields().iter();
        let empty = empty.map(|field| (field.name.clone(), field.empty.clone()));
        // Only what cannot be left as it is.
        let values = empty
            .filter(|(_, value)| value.is_boolean())
            .collect::<Row>();
        let inputs = inputs(
            &**table,
            true,
            |field| form::text(values.get(&field.name).unwrap_or(&Value::Null)),
            &FieldErrors::new(),
        );
        page(self.new_page(&user, &**table, inputs, None)?)
    }

    #[post("/{resource}/new")]
    async fn create(
        &self,
        user: CurrentUser,
        headers: HeaderMap,
        uri: Uri,
        Path(name): Path<String>,
        body: Bytes,
    ) -> Result<Response> {
        let form = own_form(&headers, &uri, &body)?;
        let table = self.creates(&user, &name)?;
        let about = table.about();
        let written = written_fields(&**table, true);
        let saved = match form::read(written, &form) {
            Ok(values) => table.create(values).await,
            Err(errors) => Err(AdminError::Fields(errors)),
        };
        match saved {
            Ok(row) => {
                let id = form::text(&row[about.id]);
                self.record("admin_created", format!("{name} {id}"), String::new())
                    .await;
                let address = row_address(&name, &id);
                Ok(Redirect::to(&format!("{address}?done=created")).into_response())
            }
            Err(error) => {
                let (status, notice, errors) = mistakes(error, &**table);
                let inputs = inputs(&**table, true, |field| given(&form, field), &errors);
                let page = self.new_page(&user, &**table, inputs, Some(notice))?;
                Ok(View(page).with_status(status))
            }
        }
    }

    #[get("/{resource}/row/{id}")]
    async fn row(
        &self,
        user: CurrentUser,
        Path((name, id)): Path<(String, String)>,
        uri: Uri,
    ) -> Result<Response> {
        let (table, may) = self.table(&user, &name)?;
        let done = form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .find(|(name, _)| name == "done")
            .and_then(|(_, value)| message(&value));
        self.show_row(&user, &**table, may, &id, done).await
    }

    #[post("/{resource}/row/{id}")]
    async fn change(
        &self,
        user: CurrentUser,
        headers: HeaderMap,
        uri: Uri,
        Path((name, id)): Path<(String, String)>,
        body: Bytes,
    ) -> Result<Response> {
        let form = own_form(&headers, &uri, &body)?;
        let (table, may) = self.table(&user, &name)?;
        if !may.edit || !table.about().can_edit {
            return Err(AppError::Forbidden);
        }
        let get = |wanted: &str| {
            let mut found = form.iter().filter(|(name, _)| name == wanted);
            found.next().map_or("", |(_, value)| value.as_str())
        };
        let saved = match form::read(written_fields(&**table, false), &form) {
            Ok(values) => table.update(&id, values, get("seen")).await,
            Err(errors) => Err(AdminError::Fields(errors)),
        };
        match saved {
            Ok(changed) => {
                if !changed.is_empty() {
                    self.record("admin_changed", format!("{name} {id}"), changed.join(", "))
                        .await;
                }
                let address = row_address(&name, &id);
                Ok(Redirect::to(&format!("{address}?done=saved")).into_response())
            }
            Err(AdminError::Data(DataError::NotFound)) => Err(AppError::NotFound),
            Err(error) => {
                let (status, notice, errors) = mistakes(error, &**table);
                let row = table.find(&id).await.map_err(internal)?;
                let row = row.ok_or(AppError::NotFound)?;
                let inputs = inputs(&**table, false, |field| given(&form, field), &errors);
                let mut page = self.row_page(&user, &**table, may, &id, &row, Some(notice))?;
                page.inputs = inputs;
                // As before, so that a change by somebody else is still found.
                get("seen").clone_into(&mut page.seen);
                Ok(View(page).with_status(status))
            }
        }
    }

    #[get("/{resource}/row/{id}/delete")]
    async fn ask_to_delete(
        &self,
        user: CurrentUser,
        Path((name, id)): Path<(String, String)>,
    ) -> Result<Response> {
        let table = self.deletes(&user, &name)?;
        let row = table.find(&id).await.map_err(internal)?;
        row.ok_or(AppError::NotFound)?;
        page(self.delete_page(&user, table.about(), &id, None)?)
    }

    #[post("/{resource}/row/{id}/delete")]
    async fn delete(
        &self,
        user: CurrentUser,
        headers: HeaderMap,
        uri: Uri,
        Path((name, id)): Path<(String, String)>,
        body: Bytes,
    ) -> Result<Response> {
        own_form(&headers, &uri, &body)?;
        let table = self.deletes(&user, &name)?;
        match table.delete(&id).await {
            Ok(true) => {
                self.record("admin_deleted", format!("{name} {id}"), String::new())
                    .await;
                Ok(Redirect::to(&format!("/admin/{name}?done=deleted")).into_response())
            }
            Ok(false) => Err(AppError::NotFound),
            Err(error) => {
                let (status, notice) = explain(error);
                let page = self.delete_page(&user, table.about(), &id, Some(notice))?;
                Ok(View(page).with_status(status))
            }
        }
    }

    #[post("/{resource}/row/{id}/do/{action}")]
    async fn act(
        &self,
        user: CurrentUser,
        headers: HeaderMap,
        uri: Uri,
        Path((name, id, action)): Path<(String, String, String)>,
        body: Bytes,
    ) -> Result<Response> {
        own_form(&headers, &uri, &body)?;
        let (table, may) = self.table(&user, &name)?;
        if !may.edit {
            return Err(AppError::Forbidden);
        }
        let notice = match table.act(&action, &id).await {
            Ok(Some(text)) => good(text),
            Ok(None) | Err(AdminError::Data(DataError::NotFound)) => {
                return Err(AppError::NotFound)
            }
            Err(error) => explain(error).1,
        };
        let detail = if notice.is_bad { "failed" } else { "" };
        self.record(
            "admin_action",
            format!("{name} {id}/{action}"),
            detail.to_owned(),
        )
        .await;
        match self.show_row(&user, &**table, may, &id, None).await {
            // The action can have removed the row.
            Err(AppError::NotFound) if !notice.is_bad => {
                Ok(Redirect::to(&format!("/admin/{name}?done=done")).into_response())
            }
            Err(error) => Err(error),
            Ok(_) => self.show_row(&user, &**table, may, &id, Some(notice)).await,
        }
    }
}

impl AdminRoutes {
    fn may(&self, user: &CurrentUser, about: &About) -> May {
        let any = |roles: &[String]| roles.iter().any(|role| user.has_role(role));
        let everything = user.has_role(&self.settings.role);
        let edit = everything || any(&about.editable_by);
        let delete = match &about.deletable_by {
            Some(roles) => any(roles),
            None => edit,
        };
        May {
            see: edit || delete || self.is_viewer(user) || any(&about.visible_to),
            edit,
            delete,
        }
    }

    /// Sees everything.
    fn is_viewer(&self, user: &CurrentUser) -> bool {
        let role = self.settings.viewer_role.as_deref();
        user.has_role(&self.settings.role) || role.is_some_and(|role| user.has_role(role))
    }

    /// The menu has only what the person may see. Somebody without anything to
    /// see does not get in.
    fn frame(&self, user: &CurrentUser, here: &str) -> Result<Frame> {
        let data = self.admin.0.iter().map(|table| table.about());
        let data = data.filter(|about| self.may(user, about).see);
        let data = data.map(|about| Link {
            title: about.title.clone(),
            address: format!("/admin/{}", about.name),
        });
        let data = data.collect::<Vec<_>>();
        let mut operations = Vec::new();
        if self.is_viewer(user) {
            for name in &self.settings.reports {
                if let Some(report) = self.shown_report(name) {
                    operations.push(Link {
                        title: report.title().to_owned(),
                        address: format!("/admin/-/{name}"),
                    });
                }
            }
        } else if data.is_empty() {
            return Err(AppError::Forbidden);
        }
        let title = self.settings.title.clone();
        Ok(Frame {
            title: title.unwrap_or_else(|| words(self.extension.application())),
            user: user.name().unwrap_or_default().to_owned(),
            logout: self.settings.logout_path.clone(),
            menu: [("Data", data), ("Operations", operations)],
            here: here.to_owned(),
        })
    }

    fn table(&self, user: &CurrentUser, name: &str) -> Result<(&Arc<dyn Table>, May)> {
        let table = self.admin.find(name).ok_or(AppError::NotFound)?;
        let may = self.may(user, table.about());
        if may.see {
            Ok((table, may))
        } else {
            Err(AppError::Forbidden)
        }
    }

    fn creates(&self, user: &CurrentUser, name: &str) -> Result<&Arc<dyn Table>> {
        let (table, may) = self.table(user, name)?;
        if may.edit && table.about().can_create {
            Ok(table)
        } else {
            Err(AppError::Forbidden)
        }
    }

    fn deletes(&self, user: &CurrentUser, name: &str) -> Result<&Arc<dyn Table>> {
        let (table, may) = self.table(user, name)?;
        if may.delete && table.about().can_delete {
            Ok(table)
        } else {
            Err(AppError::Forbidden)
        }
    }

    /// Only those that the configuration names, and never one that shows what
    /// people must not see in production.
    fn shown_report(&self, name: &str) -> Option<scafra::reports::Report> {
        if !self.settings.reports.iter().any(|known| known == name) {
            return None;
        }
        let report = self.extension.find_report(name)?;
        (!report.is_only_for_development()).then_some(report)
    }

    fn known_report(&self, user: &CurrentUser, name: &str) -> Result<scafra::reports::Report> {
        if !self.is_viewer(user) {
            return Err(AppError::Forbidden);
        }
        self.shown_report(name).ok_or(AppError::NotFound)
    }

    async fn show_report(
        &self,
        user: &CurrentUser,
        name: &str,
        notice: Option<Notice>,
    ) -> Result<Response> {
        let report = self.known_report(user, name)?;
        let value = report.read().await;
        let may_act = user.has_role(&self.settings.role);
        page(ReportPage {
            frame: self.frame(user, &format!("/admin/-/{name}"))?,
            heading: report.title().to_owned(),
            notice,
            actions: if may_act {
                pages::whole_actions(&report)
            } else {
                Vec::new()
            },
            parts: pages::parts(&report, &value, may_act),
        })
    }

    fn cell(&self, user: &CurrentUser, field: &Field, row: &Row, most: usize) -> Cell {
        let whole = form::text(row.get(&field.name).unwrap_or(&Value::Null));
        // A row that this one points at, when the person may see it.
        let parent = field
            .parent
            .filter(|_| !whole.is_empty())
            .and_then(|parent| {
                let mut tables = self.admin.0.iter().map(|table| table.about());
                tables.find(|about| about.table == parent && self.may(user, about).see)
            });
        let address = parent.map(|about| row_address(&about.name, &whole));
        let mut text = whole.chars().take(most).collect::<String>();
        if text.len() < whole.len() {
            text.push('…');
        }
        Cell {
            title: field.title.clone(),
            text,
            address,
        }
    }

    async fn show_row(
        &self,
        user: &CurrentUser,
        table: &dyn Table,
        may: May,
        id: &str,
        notice: Option<Notice>,
    ) -> Result<Response> {
        let row = table.find(id).await.map_err(internal)?;
        let row = row.ok_or(AppError::NotFound)?;
        page(self.row_page(user, table, may, id, &row, notice)?)
    }

    fn row_page(
        &self,
        user: &CurrentUser,
        table: &dyn Table,
        may: May,
        id: &str,
        row: &Row,
        notice: Option<Notice>,
    ) -> Result<RowPage> {
        let about = table.about();
        let is_form = may.edit && about.can_edit;
        let shown = table.fields().iter();
        let shown = shown.filter(|field| !about.hides(&field.name));
        let facts =
            shown.filter(|field| !is_form || !field.is_written(false) || field.parent.is_some());
        let address = row_address(&about.name, id);
        let mut buttons = Vec::new();
        if may.edit {
            for (name, title) in table.actions() {
                buttons.push(Link {
                    address: format!("{address}/do/{name}"),
                    title,
                });
            }
        }
        let value = |field: &Field| form::text(row.get(&field.name).unwrap_or(&Value::Null));
        Ok(RowPage {
            frame: self.frame(user, &format!("/admin/{}", about.name))?,
            heading: format!("{} {id}", about.title),
            notice,
            facts: facts
                .map(|field| self.cell(user, field, row, usize::MAX))
                .collect(),
            inputs: if is_form {
                inputs(table, false, value, &FieldErrors::new())
            } else {
                Vec::new()
            },
            seen: seen(row),
            buttons,
            delete: (may.delete && about.can_delete).then(|| format!("{address}/delete")),
        })
    }

    fn new_page(
        &self,
        user: &CurrentUser,
        table: &dyn Table,
        inputs: Vec<Input>,
        notice: Option<Notice>,
    ) -> Result<RowPage> {
        let about = table.about();
        Ok(RowPage {
            frame: self.frame(user, &format!("/admin/{}", about.name))?,
            heading: format!("{}: new", about.title),
            notice,
            facts: Vec::new(),
            inputs,
            seen: String::new(),
            buttons: Vec::new(),
            delete: None,
        })
    }

    fn delete_page(
        &self,
        user: &CurrentUser,
        about: &About,
        id: &str,
        notice: Option<Notice>,
    ) -> Result<Delete> {
        Ok(Delete {
            frame: self.frame(user, &format!("/admin/{}", about.name))?,
            heading: format!("Delete {} {id}?", about.title.to_lowercase()),
            notice,
            back: row_address(&about.name, id),
        })
    }

    async fn record(&self, kind: &'static str, target: String, detail: String) {
        let event = AuditEvent::new(kind).target(target);
        self.audit
            .record(if detail.is_empty() {
                event
            } else {
                event.detail(detail)
            })
            .await;
    }
}

/// The pages show data, so no cache may keep them, and nothing on them comes
/// from another place.
fn page(template: impl Template) -> Result<Response> {
    let mut response = View(template).into_response();
    guard(&mut response);
    Ok(response)
}

fn guard(response: &mut Response) {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'self'; form-action 'self'; \
             frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        headers.insert(name, header::HeaderValue::from_static(value));
    }
}

/// The fields of a form that a page of this application has sent. The browser
/// may add a login by itself, so another site must not be able to send one.
fn own_form(headers: &HeaderMap, uri: &Uri, body: &Bytes) -> Result<Form> {
    if source(headers, uri, &[]) == Source::Foreign {
        return Err(AppError::Forbidden);
    }
    let kind = headers.get(header::CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let is_form = kind.split(';').next().is_some_and(|kind| {
        kind.trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    });
    if !is_form && !body.is_empty() {
        return Err(Problem::new(415, "unsupported_media_type")
            .detail("this address takes a form")
            .into());
    }
    Ok(form_urlencoded::parse(body).into_owned().collect())
}

fn row_address(resource: &str, id: &str) -> String {
    let mut address = format!("/admin/{resource}/row/");
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            address.push(char::from(byte));
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// The columns of the list: those that were chosen, or the first ones.
fn columns(table: &dyn Table) -> Vec<&Field> {
    const MOST: usize = 8;
    let about = table.about();
    let fields = table.fields();
    let shown = |field: &&Field| !about.hides(&field.name);
    if about.columns.is_empty() {
        let not_long =
            |field: &&Field| field.kind != Kind::Json && field.role != FieldRole::Version;
        return fields
            .iter()
            .filter(shown)
            .filter(not_long)
            .take(MOST)
            .collect();
    }
    let named = |name: &String| fields.iter().find(|field| field.name == *name);
    about
        .columns
        .iter()
        .filter_map(named)
        .filter(shown)
        .collect()
}

/// The fields that the form has. What is hidden cannot be written either.
fn written_fields(table: &dyn Table, is_new: bool) -> impl Iterator<Item = &Field> {
    let about = table.about();
    let fields = table.fields().iter();
    fields.filter(move |field| field.is_written(is_new) && !about.hides(&field.name))
}

fn inputs(
    table: &dyn Table,
    is_new: bool,
    value: impl Fn(&Field) -> String,
    errors: &FieldErrors,
) -> Vec<Input> {
    let error = |name: &str| {
        let mut found = errors.0.iter().filter(|error| error.field == name);
        found.next().map(|error| error.message.as_str())
    };
    written_fields(table, is_new)
        .map(|field| Input::new(field, value(field), error(&field.name)))
        .collect()
}

/// What the person wrote, to show it again.
fn given(form: &Form, field: &Field) -> String {
    let name = form::input(&field.name);
    let mut found = form.iter().filter(|(given, _)| *given == name);
    found
        .next()
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn good(text: impl Into<String>) -> Notice {
    Notice {
        text: text.into(),
        is_bad: false,
    }
}

fn bad(text: impl Into<String>) -> Notice {
    Notice {
        text: text.into(),
        is_bad: true,
    }
}

/// Texts for the address after something was done. Anybody can write an
/// address, so it can only choose between these.
fn message(done: &str) -> Option<Notice> {
    Some(good(match done {
        "saved" => "The row is saved.",
        "created" => "The row is made.",
        "deleted" => "The row is deleted.",
        "done" => "It is done.",
        _ => return None,
    }))
}

fn internal(error: AdminError) -> AppError {
    match error {
        AdminError::Data(error) => error.into(),
        AdminError::App(error) => error,
        AdminError::Fields(_) => AppError::NotFound,
        AdminError::Refused(text) => AppError::Internal(text),
    }
}

/// The status and a text for the person. What went wrong in the database is in
/// the log only.
fn explain(error: AdminError) -> (StatusCode, Notice) {
    let (status, text) = match error {
        AdminError::Refused(text) => (StatusCode::UNPROCESSABLE_ENTITY, text),
        AdminError::Fields(errors) => {
            let errors = errors.0.iter();
            let errors = errors.map(|error| format!("{} {}", words(&error.field), error.message));
            let text = errors.collect::<Vec<_>>().join(", ");
            (StatusCode::UNPROCESSABLE_ENTITY, text)
        }
        AdminError::Data(DataError::Stale) => (
            StatusCode::CONFLICT,
            "Somebody else has changed the row. Open it again to see the change.".to_owned(),
        ),
        AdminError::Data(DataError::Conflict { .. }) => (
            StatusCode::CONFLICT,
            "Another row has one of these values already, and it must be unique.".to_owned(),
        ),
        AdminError::Data(DataError::InvalidReference { .. }) => (
            StatusCode::CONFLICT,
            "Other rows use this one, or it points at a row that does not exist.".to_owned(),
        ),
        AdminError::Data(DataError::InvalidValue { .. }) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "The database does not accept one of the values.".to_owned(),
        ),
        AdminError::Data(DataError::NoTenant) => (
            StatusCode::CONFLICT,
            "The rows belong to customers, and your user belongs to none.".to_owned(),
        ),
        AdminError::Data(error) => {
            tracing::error!(%error, "an administration page could not use the database");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "The database did not answer as it should. The log has more.".to_owned(),
            )
        }
        AdminError::App(AppError::PublicValidation(text)) => {
            (StatusCode::UNPROCESSABLE_ENTITY, text)
        }
        AdminError::App(error) => {
            tracing::error!(%error, "an action on an administration page failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "It could not be done. The log has more.".to_owned(),
            )
        }
    };
    (status, bad(text))
}

/// Mistakes at their fields. One in a field that the form does not have is in
/// the text above it.
fn mistakes(error: AdminError, table: &dyn Table) -> (StatusCode, Notice, FieldErrors) {
    match error {
        AdminError::Fields(errors) => {
            let is_known = |name: &str| {
                let about = table.about();
                let mut fields = table.fields().iter();
                fields.any(|field| field.name == name && !about.hides(name))
            };
            let (known, others) = errors
                .0
                .into_iter()
                .partition::<Vec<_>, _>(|error| is_known(&error.field));
            let notice = if others.is_empty() {
                bad("Some of the fields must be corrected.")
            } else {
                explain(AdminError::Fields(FieldErrors(others))).1
            };
            (StatusCode::UNPROCESSABLE_ENTITY, notice, FieldErrors(known))
        }
        error => {
            let (status, notice) = explain(error);
            (status, notice, FieldErrors::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_one_part_of_the_address() {
        assert_eq!(row_address("orders", "7"), "/admin/orders/row/7");
        assert_eq!(
            row_address("pages", "../a b?ø"),
            "/admin/pages/row/..%2Fa%20b%3F%C3%B8"
        );
    }

    #[test]
    fn a_form_must_come_from_a_page_here() {
        let form = |headers: &[(&'static str, &'static str)]| {
            let mut map = HeaderMap::new();
            map.insert("host", "shop.example".parse().expect("a value"));
            map.insert(
                "content-type",
                "application/x-www-form-urlencoded"
                    .parse()
                    .expect("a value"),
            );
            for (name, value) in headers {
                map.insert(*name, value.parse().expect("a value"));
            }
            own_form(
                &map,
                &Uri::from_static("/admin"),
                &Bytes::from_static(b"a=1&b=x+y"),
            )
        };
        let expected = [("a", "1"), ("b", "x y")].map(|(name, value)| (name.into(), value.into()));
        assert_eq!(
            form(&[("sec-fetch-site", "same-origin")]).expect("ours"),
            expected
        );
        assert!(form(&[("sec-fetch-site", "same-site")]).is_err());
        assert!(form(&[("origin", "https://evil.example")]).is_err());
        assert!(form(&[("content-type", "text/plain")]).is_err());
    }
}
