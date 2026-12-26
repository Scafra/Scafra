"use strict";
// Every value is put in the page as text. Nothing from the application is HTML,
// apart from a mail, which gets a frame without scripts and without an origin.
const base = "/_scafra";
const at = (id) => document.getElementById(id);
const live = ["requests", "jobs", "mail"];
// JSON objects have no order, so what identifies a row goes first.
const first = ["at", "name", "key", "method", "path", "route", "output", "component", "version", "to", "subject", "status", "state", "up", "met", "running", "value", "milliseconds", "statements", "warning", "schedule", "next"];
const place = (key) => (first.includes(key) ? first.indexOf(key) : first.length);
let reports = [];
let shown = null;

function make(name, content, properties) {
  const element = Object.assign(document.createElement(name), properties);
  element.append(...[content ?? []].flat());
  return element;
}

async function ask(path, options) {
  const answer = await fetch(base + "/api" + path, options);
  const value = await answer.json();
  if (!answer.ok) throw new Error(value.detail ?? "the application answered " + answer.status);
  return value;
}

function say(text, bad) {
  at("message").textContent = text;
  at("message").className = bad ? "bad" : "";
}

const words = (key) => key.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase();
const isTable = (value) =>
  Array.isArray(value) && value.length > 0 && value.every((row) => row && typeof row === "object" && !Array.isArray(row));

function show(value, key) {
  if (value === null || value === undefined || value === "") return make("span", "–", { className: "quiet" });
  if (typeof value === "boolean") return make("span", value ? "yes" : "no", { className: !value ? "quiet" : key === "failed" ? "bad" : "good" });
  if (key === "trace") return make("span", value.slice(0, 8), { title: value });
  if (key === "html") {
    const frame = make("iframe", [], { title: "The message", srcdoc: value });
    frame.setAttribute("sandbox", "");
    return folded("show", frame);
  }
  if (typeof value === "number" && ["next", "lastStarted", "at"].includes(key)) {
    const time = new Date(value * 1000);
    return make("time", time.toLocaleString(), { dateTime: time.toISOString() });
  }
  if (isTable(value)) return folded(value.length + (value.length === 1 ? " entry" : " entries"), table(value));
  if (Array.isArray(value)) return document.createTextNode(value.map((part) => (typeof part === "object" ? JSON.stringify(part) : part)).join(", ") || "–");
  if (typeof value === "object") {
    const parts = Object.entries(value).map(([name, part]) => make("div", [make("span", words(name) + ": ", { className: "quiet" }), show(part, name)]));
    return make("div", parts);
  }
  const text = String(value);
  return text.length > 400 || text.includes("\n") ? folded(text.slice(0, 80) + "…", make("pre", text)) : document.createTextNode(text);
}

function folded(title, content) {
  return make("details", [make("summary", title), content]);
}

function table(rows, actions = []) {
  const keys = [...new Set(rows.flatMap(Object.keys))].sort((a, b) => place(a) - place(b));
  const head = make("tr", keys.map((key) => make("th", words(key), { scope: "col" })));
  if (actions.length) head.append(make("th", "do", { scope: "col" }));
  const body = rows.map((row) => {
    const line = make("tr", keys.map((key) => make("td", show(row[key], key), { className: tone(key, row[key]) })));
    if (actions.length) line.append(make("td", actions.map((action) => rowButton(action, row))));
    return line;
  });
  const whole = make("table", [make("thead", head), make("tbody", body)]);
  return make("div", whole, { className: "scroll" });
}

function tone(key, value) {
  if (key === "warning" || key === "lastError") return "bad";
  if (key === "status") return value >= 500 ? "bad" : value < 400 ? "good" : "";
  return "";
}

function rowButton(action, row) {
  if (action.text) {
    const input = make("input", [], { name: action.text, required: true, size: 6 });
    input.setAttribute("aria-label", words(action.text));
    const form = make("form", [input, make("button", action.title)]);
    form.onsubmit = (event) => {
      event.preventDefault();
      act(action, { [action.field]: row[action.field], [action.text]: input.value });
    };
    return form;
  }
  const button = make("button", action.title, { type: "button" });
  button.onclick = () => act(action, { [action.field]: row[action.field] });
  return button;
}

async function act(action, input) {
  try {
    await ask(`/${shown}/${action.name}`, {
      method: "POST",
      headers: { "content-type": "application/json", "x-scafra-dev": "1" },
      body: JSON.stringify(input),
    });
    say(action.title + ": done");
  } catch (problem) {
    say(action.title + ": " + problem.message, true);
  }
  await draw();
}

function forms(report) {
  return report.actions.filter((action) => action.input !== "row").map((action) => {
    const parts = [make("button", action.title)];
    let input = null;
    if (action.input === "text") {
      input = make("input", [], { name: action.field, required: true });
      input.setAttribute("aria-label", words(action.field));
      parts.unshift(input);
    }
    const form = make("form", parts);
    form.onsubmit = (event) => {
      event.preventDefault();
      act(action, input ? { [action.field]: input.value } : {});
    };
    return form;
  });
}

function view(value, report) {
  const rowActions = report.actions.filter((action) => action.input === "row");
  if (isTable(value)) return [table(value, rowActions)];
  if (Array.isArray(value)) return [make("p", "Nothing yet.", { className: "quiet" })];
  if (value && typeof value === "object") {
    return Object.entries(value).flatMap(([key, part]) => [
      make("h3", words(key)),
      isTable(part) ? table(part) : make("div", show(part, key)),
    ]);
  }
  return [make("pre", String(value))];
}

async function draw() {
  const report = reports.find((candidate) => candidate.name === shown);
  const page = shown;
  const parts = report ? view(await ask("/" + page), report) : await overview();
  // The person may have gone on to another page.
  if (page !== shown) return;
  at("view").replaceChildren(...parts);
  narrow();
}

async function overview() {
  const app = await ask("");
  const facts = { version: app.version, commit: app.commit, built: app.builtAt };
  return [
    make("h3", "application"), make("div", show(facts)),
    make("h3", "health"), app.health.length ? table(app.health) : make("p", "No checks.", { className: "quiet" }),
  ];
}

function narrow() {
  const wanted = at("filter").value.toLowerCase();
  for (const row of document.querySelectorAll("#view > .scroll > table > tbody > tr")) {
    row.hidden = !row.textContent.toLowerCase().includes(wanted);
  }
}

async function open() {
  shown = location.hash.slice(1) || "overview";
  const report = reports.find((candidate) => candidate.name === shown);
  at("title").textContent = report ? report.title : "Overview";
  at("filter").value = "";
  at("actions").replaceChildren(...(report ? forms(report) : []));
  for (const link of document.querySelectorAll("nav a")) {
    if (link.hash === "#" + shown) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  say("");
  try {
    await draw();
  } catch (problem) {
    say(problem.message, true);
  }
}

async function begin() {
  const app = await ask("");
  reports = app.reports;
  at("name").textContent = app.name ?? "Scafra";
  at("version").textContent = [app.version, app.commit?.slice(0, 9)].filter(Boolean).join(" · ");
  document.title = (app.name ?? "Scafra") + " · Dev UI";
  const link = (name, title) => make("li", make("a", title, { href: "#" + name }));
  at("pages").replaceChildren(link("overview", "Overview"), ...reports.map((report) => link(report.name, report.title)));
  at("filter").oninput = narrow;
  addEventListener("hashchange", open);
  await open();
  setInterval(() => {
    const busy = document.hidden || !live.includes(shown) || document.querySelector("#view details[open]");
    if (!busy) draw().catch((problem) => say(problem.message, true));
  }, 2000);
}

begin().catch((problem) => say(problem.message, true));
