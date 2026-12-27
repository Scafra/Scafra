//! What the templates show.

use std::fmt::Write as _;

use scafra::reports::{Input as Needs, Report};
use scafra_views::{askama, Template};
use serde_json::Value;

use crate::{
    form::{self, Field, Kind},
    resource::words,
};

pub(crate) struct Link {
    pub(crate) title: String,
    pub(crate) address: String,
}

/// What is around every page.
pub(crate) struct Frame {
    pub(crate) title: String,
    pub(crate) user: String,
    pub(crate) logout: Option<String>,
    pub(crate) menu: [(&'static str, Vec<Link>); 2],
    pub(crate) here: String,
}

pub(crate) struct Notice {
    pub(crate) text: String,
    pub(crate) is_bad: bool,
}

pub(crate) struct Card {
    pub(crate) title: String,
    pub(crate) address: String,
    pub(crate) count: i64,
}

#[derive(Template)]
#[template(path = "home.html")]
pub(crate) struct Home {
    pub(crate) frame: Frame,
    pub(crate) heading: String,
    pub(crate) notice: Option<Notice>,
    pub(crate) counts: Vec<Card>,
}

pub(crate) struct Filter {
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) value: String,
    pub(crate) choices: Vec<String>,
}

pub(crate) struct Column {
    pub(crate) title: String,
    /// Sorts the list.
    pub(crate) address: Option<String>,
    pub(crate) mark: &'static str,
}

pub(crate) struct Cell {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) address: Option<String>,
}

pub(crate) struct Line {
    pub(crate) id: String,
    pub(crate) address: String,
    pub(crate) cells: Vec<Cell>,
}

#[derive(Template)]
#[template(path = "list.html")]
pub(crate) struct List {
    pub(crate) frame: Frame,
    pub(crate) heading: String,
    pub(crate) notice: Option<Notice>,
    pub(crate) new_address: Option<String>,
    pub(crate) filters: Vec<Filter>,
    pub(crate) sort: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Line>,
    pub(crate) previous: Option<String>,
    pub(crate) next: Option<String>,
}

pub(crate) enum Control {
    Choice(Vec<String>),
    Switch,
    Long,
    Line {
        kind: &'static str,
        longest: Option<u64>,
    },
}

pub(crate) struct Input {
    pub(crate) name: String,
    pub(crate) title: String,
    pub(crate) help: String,
    pub(crate) error: String,
    pub(crate) value: String,
    pub(crate) example: &'static str,
    pub(crate) optional: bool,
    pub(crate) control: Control,
    /// What a screen reader reads with the input.
    pub(crate) described: askama::filters::Safe<String>,
}

impl Input {
    pub(crate) fn new(field: &Field, value: String, error: Option<&str>) -> Self {
        let name = form::input(&field.name);
        let mut about = Vec::new();
        if !field.help.is_empty() {
            about.push(format!("{name}-help"));
        }
        if error.is_some() {
            about.push(format!("{name}-error"));
        }
        // The name of a field of a struct needs no escaping, but a name from
        // `serde` can have anything in it.
        let is_plain = |character: char| character.is_alphanumeric() || "_-.".contains(character);
        let mut described = String::new();
        if error.is_some() {
            described.push_str(" aria-invalid=\"true\"");
        }
        if !about.is_empty() && name.chars().all(is_plain) {
            let _ = write!(described, " aria-describedby=\"{}\"", about.join(" "));
        }
        let (control, example) = match &field.kind {
            Kind::Choice(choices) => (Control::Choice(choices.clone()), ""),
            Kind::Switch if field.optional => (
                Control::Choice(vec!["true".to_owned(), "false".to_owned()]),
                "",
            ),
            Kind::Switch => (Control::Switch, ""),
            Kind::Json => (Control::Long, ""),
            // A line would lose the line breaks.
            Kind::Text { longest, example }
                if example.is_empty()
                    && (value.contains('\n') || longest.is_some_and(|most| most > 250)) =>
            {
                (Control::Long, "")
            }
            Kind::Text { example, longest } => (
                Control::Line {
                    kind: "text",
                    longest: *longest,
                },
                *example,
            ),
            Kind::Integer => (
                Control::Line {
                    kind: "numeric",
                    longest: None,
                },
                "",
            ),
            Kind::Number => (
                Control::Line {
                    kind: "decimal",
                    longest: None,
                },
                "",
            ),
        };
        Self {
            name,
            title: field.title.clone(),
            help: field.help.clone(),
            error: error.unwrap_or_default().to_owned(),
            value,
            example,
            optional: field.optional,
            control,
            described: askama::filters::Safe(described),
        }
    }
}

#[derive(Template)]
#[template(path = "row.html")]
pub(crate) struct RowPage {
    pub(crate) frame: Frame,
    pub(crate) heading: String,
    pub(crate) notice: Option<Notice>,
    pub(crate) facts: Vec<Cell>,
    pub(crate) inputs: Vec<Input>,
    pub(crate) seen: String,
    pub(crate) buttons: Vec<Link>,
    pub(crate) delete: Option<String>,
}

#[derive(Template)]
#[template(path = "delete.html")]
pub(crate) struct Delete {
    pub(crate) frame: Frame,
    pub(crate) heading: String,
    pub(crate) notice: Option<Notice>,
    pub(crate) back: String,
}

pub(crate) struct WholeAction {
    pub(crate) address: String,
    pub(crate) title: String,
    /// The name and the title of the text that it needs.
    pub(crate) field: Option<(String, String)>,
}

pub(crate) struct RowButton {
    pub(crate) address: String,
    pub(crate) title: String,
    pub(crate) field: String,
    pub(crate) value: String,
    /// The name and the label of a text that the person writes.
    pub(crate) text: Option<(String, String)>,
}

pub(crate) struct ReportLine {
    pub(crate) cells: Vec<String>,
    pub(crate) buttons: Vec<RowButton>,
}

/// A table, or a text, with a title when there are several.
#[derive(Default)]
pub(crate) struct Part {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) titles: Vec<String>,
    pub(crate) rows: Vec<ReportLine>,
    pub(crate) has_buttons: bool,
}

#[derive(Template)]
#[template(path = "report.html")]
pub(crate) struct ReportPage {
    pub(crate) frame: Frame,
    pub(crate) heading: String,
    pub(crate) notice: Option<Notice>,
    pub(crate) actions: Vec<WholeAction>,
    pub(crate) parts: Vec<Part>,
}

/// JSON has no order, so what tells rows apart goes first.
const FIRST: [&str; 18] = [
    "at",
    "name",
    "key",
    "description",
    "state",
    "kind",
    "user",
    "target",
    "schedule",
    "running",
    "on",
    "done",
    "total",
    "attempts",
    "lastError",
    "next",
    "runAt",
    "createdAt",
];
/// Seconds since 1970.
const TIMES: [&str; 9] = [
    "at",
    "next",
    "lastStarted",
    "runAt",
    "createdAt",
    "startedAt",
    "endedAt",
    "changedAt",
    "until",
];

pub(crate) fn whole_actions(report: &Report) -> Vec<WholeAction> {
    let address = |name: &str| format!("/admin/-/{}/{name}", report.name());
    let actions = report.actions().iter().filter_map(|action| {
        let field = match action.input() {
            Needs::None => None,
            Needs::Text(field) => Some((field.to_string(), words(field))),
            _ => return None,
        };
        Some(WholeAction {
            address: address(action.name()),
            title: action.title().to_owned(),
            field,
        })
    });
    actions.collect()
}

/// What the report says, as tables. `may_act` adds the buttons.
pub(crate) fn parts(report: &Report, value: &Value, may_act: bool) -> Vec<Part> {
    match value {
        Value::Array(rows) if rows.is_empty() => Vec::new(),
        Value::Array(rows) => vec![table(report, String::new(), rows, may_act)],
        Value::Object(all) => {
            let part = |(name, value): (&String, &Value)| match value {
                Value::Array(rows) if rows.iter().any(Value::is_object) => {
                    table(report, words(name), rows, may_act)
                }
                other => Part {
                    title: words(name),
                    text: show(name, other),
                    ..Part::default()
                },
            };
            all.iter().map(part).collect()
        }
        other => vec![Part {
            text: show("", other),
            ..Part::default()
        }],
    }
}

fn table(report: &Report, title: String, rows: &[Value], may_act: bool) -> Part {
    let mut names = Vec::<&str>::new();
    for (name, value) in rows.iter().filter_map(Value::as_object).flatten() {
        // A column that is empty in every row says nothing.
        if !value.is_null() && !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    let place = |name: &&str| {
        FIRST
            .iter()
            .position(|first| first == name)
            .unwrap_or(FIRST.len())
    };
    names.sort_by_key(place);
    let lines = rows.iter().map(|row| {
        let cells = names.iter().map(|name| show(name, &row[*name])).collect();
        let buttons = report
            .actions()
            .iter()
            .filter(|_| may_act)
            .filter_map(|action| {
                let (field, text) = match action.input() {
                    Needs::Row(field) => (field, None),
                    Needs::RowText(field, text) => (field, Some((text.to_string(), words(text)))),
                    _ => return None,
                };
                // A row without it cannot be told apart.
                let value = row.get(&**field).filter(|value| !value.is_null())?;
                Some(RowButton {
                    address: format!("/admin/-/{}/{}", report.name(), action.name()),
                    title: action.title().to_owned(),
                    field: field.to_string(),
                    value: form::text(value),
                    text,
                })
            });
        ReportLine {
            cells,
            buttons: buttons.collect(),
        }
    });
    let rows = lines.collect::<Vec<_>>();
    Part {
        title,
        text: String::new(),
        titles: names.iter().map(|name| words(name)).collect(),
        has_buttons: rows.iter().any(|row| !row.buttons.is_empty()),
        rows,
    }
}

fn show(name: &str, value: &Value) -> String {
    match value {
        Value::Number(seconds) if TIMES.contains(&name) => {
            seconds.as_i64().map_or_else(|| value.to_string(), time)
        }
        Value::Bool(yes) => (if *yes { "yes" } else { "no" }).to_owned(),
        other => form::text(other),
    }
}

/// `2026-12-24 18:00:00 UTC`
fn time(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let second = seconds.rem_euclid(86_400);
    // The number of days since 0000-03-01, in eras of 400 years.
    let shifted = days.saturating_add(719_468);
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        second / 3_600,
        second / 60 % 60,
        second % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_for_people() {
        assert_eq!(time(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(time(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(time(1_798_135_445), "2026-12-24 18:04:05 UTC");
    }
}
