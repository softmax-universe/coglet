//! Chrome tools for the Computer planner. The app owns every permission: it runs
//! each operation through its site rules and Stop, and may refuse any of them.
//! This module only shapes calls for the model and page text for the prompt.
pub mod edit;

use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod act;
pub mod attach;
mod attention;
mod blocked;
pub mod code;
mod hints;
pub mod look;
mod matches;
pub mod media;
pub mod output;
pub mod prompt;
pub mod reading;
pub mod script;
pub mod tabs;
mod task;
pub mod watch;
pub use task::{INSTRUCTIONS as TASK_INSTRUCTIONS, MAY_HAVE_ACTED, ONE_TASK, TASK, first};

/// Operations the app may offer. `browser.commit` is left out on purpose: this
/// route never submits, sends or buys anything. The app turns four of
/// those in `CARD_EACH_TIME` into one fixed kind of commit step, with its own card. For
/// `browser.attach_file` the extension shows the card.
pub const OPERATIONS: [&str; 30] = [
    "browser.open",
    "browser.use_open_tab",
    "browser.continue_tab",
    "browser.list_tabs",
    "browser.arrange_tabs",
    "browser.media",
    "browser.picture",
    "browser.save_text",
    "browser.watch",
    "browser.watches",
    "browser.print",
    "browser.load_more",
    "browser.aloud",
    "browser.snapshot",
    "browser.extract",
    "browser.query",
    "browser.edit",
    "browser.kept",
    "browser.batch",
    "browser.keep",
    "browser.close",
    "browser.downloads",
    "browser.bookmarks",
    "browser.history",
    "browser.cookies",
    "browser.start_download",
    "browser.add_bookmark",
    "browser.delete_cookies",
    "browser.add_script",
    "browser.attach_file",
];
pub const CARD_EACH_TIME: [&str; 5] = [
    "browser.start_download",
    "browser.add_bookmark",
    "browser.delete_cookies",
    "browser.add_script",
    "browser.attach_file",
];
const CARD_ONCE_PER_TASK: [&str; 2] = ["browser.history", "browser.cookies"];
pub const MAX_PAGE_BYTES: usize = 12_000;
/// Results that hold what a page says.
pub const PAGE_KEYS: [&str; 6] = [
    "untrusted_tabs",
    "untrusted_page",
    "untrusted_text",
    "untrusted_matches",
    "untrusted_value",
    "untrusted_output",
];
/// Page views always kept in the conversation. Short ones, such as an answer to
/// a query, stay longer: as long as all of them fit in the size of this many.
const KEPT_PAGES: usize = 2;
/// Downloads, bookmarks, visits or cookies in one answer.
pub const MAX_LIST_BYTES: usize = 8_000;
/// The app's limit for the text it quotes on a card.
const MAX_SUMMARY_BYTES: usize = 256;
/// Fields this module fills in. A model that supplies one is guessing.
const OWN_FIELDS: [&str; 6] = [
    "nav_seq",
    "task_label",
    "max_nodes",
    "max_bytes",
    "start_ms",
    "end_ms",
];

pub fn is_browser(capability: &str) -> bool {
    capability == TASK || OPERATIONS.contains(&capability)
}

/// Whether the app may hold this call while the person answers a card.
pub fn may_ask(capability: &str) -> bool {
    CARD_EACH_TIME.contains(&capability) || CARD_ONCE_PER_TASK.contains(&capability)
}

/// Once page text is in the conversation it could be steering the model, so
/// the turn may only keep browsing (inside the site rules) and show text cards.
pub fn allowed_after_page(capability: &str) -> bool {
    is_browser(capability) || matches!(capability, "overlay.card" | "overlay.clear")
}

/// Model-facing name, description and parameters. They replace whatever the
/// app registered, so the prompt and the argument handling always match.
pub fn tool(capability: &str) -> Option<(&'static str, &'static str, Value)> {
    let tab = json!({"type": "integer"});
    let summary = json!({"type": "string", "description": "One short sentence for the card: what this does and why. At most 200 characters."});
    let origin =
        json!({"type": "string", "description": "The site alone, such as https://example.com"});
    let (name, description, properties, required) = match capability {
        TASK => task::tool(),
        "browser.open" => (
            "chrome_open",
            "Open an http or https URL in a new Chrome tab, or in tab_id. Returns the page.",
            json!({"url": {"type": "string"}, "tab_id": tab}),
            json!(["url"]),
        ),
        "browser.use_open_tab" => (
            "chrome_use_open_tab",
            "See and work in the page the person is looking at, the front tab in Chrome. Returns the page, and what they selected, point at and clicked. The first step for a request about anything on it, before any other Chrome tool. It is their tab: it stays open, and you can neither close it nor load another address in it.",
            json!({}),
            json!([]),
        ),
        "browser.continue_tab" => (
            "chrome_continue_tab",
            "Go on in a tab from an earlier request in this conversation. Returns its page as it is now, and other_tabs if there are more. Leave out tab_id for the most likely one.",
            json!({"tab_id": {"type": "integer", "description": "From other_tabs."}}),
            json!([]),
        ),
        "browser.snapshot" => (
            "chrome_snapshot",
            "Look at a tab again. Returns its text and controls with fresh refs. query keeps only matching names.",
            json!({"tab_id": tab, "query": {"type": "string"}}),
            json!(["tab_id"]),
        ),
        "browser.extract" => (
            "chrome_extract",
            "Read a tab's main text, tables or links in full. Returns no refs.",
            json!({"tab_id": tab, "mode": {"type": "string", "enum": ["article", "tables", "links"]}, "text_offset": {"type":"integer","minimum":0,"maximum":reading::MAX_SOURCE_BYTES}}),
            json!(["tab_id", "mode"]),
        ),
        "browser.query" => (
            "chrome_query",
            "Find parts of a tab's page with an XPath 1.0 expression, such as //button[contains(., 'Close')] or //dialog. Searches all of <body>, also what chrome_snapshot left out, and returns refs. Not there: <title> and <meta>, frames, and attributes such as style, onclick and most data- ones. With depth 1 to 8 it outlines what is inside each match: start with //body and depth 3 to learn how a page is built. columns gives one row per match.",
            json!({
                "tab_id": tab,
                "xpath": {"type": "string", "description": "At most 1024 bytes. Element and attribute names are lower case. count(//tr) and string(//h1) give a value."},
                "ref": {"type": "string", "description": "Start at this element instead of the whole page. Then write a relative path, such as .//a or ancestor::li[1]."},
                "columns": {"type": "object", "additionalProperties": {"type": "string"}, "description": "1 to 12 names, each with an XPath relative to the match, such as {\"name\": \".//h2\", \"link\": \".//a/@href\"}."},
                "depth": {"type": "integer", "description": "Levels to show below each match, 0 to 8."}
            }),
            json!(["tab_id", "xpath"]),
        ),
        "browser.batch" => (
            "chrome_act",
            "Run 1 to 20 steps in order on the page last shown for tab_id. Stops at the first failure or navigation and returns the resulting page.",
            json!({"tab_id": tab, "steps": {"type": "array", "items": act::step_schema()}}),
            json!(["tab_id", "steps"]),
        ),
        "browser.keep" => (
            "chrome_keep",
            "Leave a tab open after this task: result if the person should see it, waiting if the person must do something in it.",
            json!({"tab_id": tab, "why": {"type": "string", "enum": ["result", "waiting"]}}),
            json!(["tab_id", "why"]),
        ),
        "browser.close" => (
            "chrome_close",
            "Close a tab you opened.",
            json!({"tab_id": tab}),
            json!(["tab_id"]),
        ),
        "browser.start_download" => (
            "chrome_download",
            "Save the file at a URL to the person's Downloads folder, after they approve it. Needs a tab you opened. chrome_extract with mode links gives addresses without anything after a ? or #. If the file may need that part, keep the page as waiting instead and name the link to press.",
            json!({"tab_id": tab, "url": {"type": "string"}, "summary": summary}),
            json!(["tab_id", "url", "summary"]),
        ),
        "browser.downloads" => (
            "chrome_downloads",
            "List the files you downloaded in this task, newest first, and whether each has finished.",
            json!({}),
            json!([]),
        ),
        "browser.add_bookmark" => (
            "chrome_add_bookmark",
            "Bookmark a page, after the person approves it. Needs a tab you opened.",
            json!({"tab_id": tab, "url": {"type": "string"}, "title": {"type": "string", "description": "At most 96 bytes."}, "summary": summary}),
            json!(["tab_id", "url", "title", "summary"]),
        ),
        "browser.bookmarks" => (
            "chrome_bookmarks",
            "Search the titles and addresses of the person's bookmarks on sites Softmax can use.",
            json!({"query": {"type": "string"}}),
            json!(["query"]),
        ),
        "browser.history" => (
            "chrome_history",
            "Search the person's browsing history on sites Softmax can use, newest first. Leave out query to list everything in the period.",
            json!({
                "query": {"type": "string", "description": "Text in the title or address."},
                "from_hours_ago": {"type": "integer", "description": "Start of the period. Leave out for all of it."},
                "to_hours_ago": {"type": "integer", "description": "End of the period. Leave out for now."}
            }),
            json!([]),
        ),
        "browser.cookies" => (
            "chrome_cookies",
            "List one site's cookies. Their values are never shown.",
            json!({"origin": origin}),
            json!(["origin"]),
        ),
        "browser.delete_cookies" => (
            "chrome_delete_cookies",
            "Delete 1 to 8 of one site's cookies by name, after the person approves it. This can sign them out. Needs a tab you opened.",
            json!({"tab_id": tab, "origin": origin, "names": {"type": "array", "items": {"type": "string"}}, "summary": summary}),
            json!(["tab_id", "origin", "names", "summary"]),
        ),
        _ => tabs::tool(capability)
            .or_else(|| media::tool(capability))
            .or_else(|| watch::tool(capability))
            .or_else(|| edit::tool(capability))
            .or_else(|| output::tool(capability))
            .or_else(|| hints::tool(capability))
            .or_else(|| script::tool(capability))
            .or_else(|| attach::tool(capability))?,
    };
    Some((
        name,
        description,
        json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false}),
    ))
}

/// What one turn has seen of its own tabs.
pub struct Session {
    /// When the turn started, for periods given in hours.
    now: SystemTime,
    /// Newest navigation number per tab.
    tabs: BTreeMap<u64, u64>,
    /// The same, frozen when the model wrote its current reply. Its refs belong
    /// to these pages, not to one that a sibling call in the reply has loaded.
    shown: BTreeMap<u64, u64>,
    /// Tabs that are the person's own.
    persons: BTreeSet<u64>,
    /// Names for the columns of the query that is running, in the order sent.
    columns: Vec<String>,
    read_page: bool,
    used: bool,
    /// Whether the model has `chrome_query`.
    pub queries: bool,
    /// Pictures that the model has yet to see.
    pub pictures: Vec<media::Picture>,
    hints: hints::Hints,
    reading: reading::Reading,
}
impl Session {
    pub fn new(now: SystemTime) -> Self {
        Self {
            now,
            tabs: BTreeMap::new(),
            shown: BTreeMap::new(),
            persons: BTreeSet::new(),
            columns: Vec::new(),
            read_page: false,
            used: false,
            queries: false,
            pictures: Vec::new(),
            hints: hints::Hints::default(),
            reading: reading::Reading::default(),
        }
    }
    /// What the person asked for, so that reminders fit it.
    pub fn about(&mut self, text: &str) {
        self.hints.request(text);
    }
    pub fn recall(&mut self, text: &str) {
        self.hints.recall(text);
    }
    pub fn begin_reply(&mut self) {
        self.shown = self.tabs.clone();
    }
    pub fn used(&self) -> bool {
        self.used
    }
    pub fn read_page(&self) -> bool {
        self.read_page
    }

    /// Arguments for the app, or a reason the model can act on.
    pub fn request(&mut self, capability: &str, args: Value) -> Result<Value, &'static str> {
        self.used = true;
        let Value::Object(mut args) = args else {
            return Err("arguments must be an object");
        };
        if OWN_FIELDS.iter().any(|field| args.contains_key(*field)) {
            return Err("only the arguments in the tool's schema are allowed");
        }
        self.hints.asked(capability, &args);
        if self.hints.cut_address(&args) {
            return Err(hints::CUT);
        }
        let tabless = matches!(
            capability,
            TASK | "browser.open"
                | "browser.use_open_tab"
                | "browser.list_tabs"
                | "browser.arrange_tabs"
                | "browser.save_text"
                | "browser.watches"
                | "browser.aloud"
                | "browser.downloads"
                | "browser.kept"
                | "browser.bookmarks"
                | "browser.history"
                | "browser.cookies"
        );
        let tab = args.get("tab_id").and_then(Value::as_u64);
        if matches!(
            capability,
            "browser.open" | "browser.keep" | "browser.close"
        ) && tab.is_some_and(|tab| self.persons.contains(&tab))
        {
            return Err(
                "that is the person's own tab. It stays open by itself; to load an address, leave out tab_id",
            );
        }
        let nav_seq = match args.get("tab_id") {
            // Not in this task yet. The app knows which tabs it may name.
            _ if capability == "browser.continue_tab" => None,
            None if tabless => None,
            id => Some(
                *id.and_then(Value::as_u64)
                    .and_then(|id| self.shown.get(&id))
                    .ok_or("unknown tab_id; use a tab from this task, or chrome_continue_tab for one in other_tabs")?,
            ),
        };
        // Refs count up again on each page, so an old one can name something else.
        if matches!(capability, "browser.query" | "browser.picture")
            && args.contains_key("ref")
            && let Some(tab) = tab
            && (nav_seq == Some(0) || self.tabs.get(&tab).copied() != nav_seq)
        {
            return Err("this tab has another page now. Take a snapshot, then use its refs");
        }
        match capability {
            "browser.snapshot" => {
                args.insert("max_nodes".into(), json!(256));
            }
            "browser.extract" => {
                if !self.reading.request(&mut args)? {
                    args.insert("max_bytes".into(), json!(MAX_PAGE_BYTES));
                }
            }
            "browser.media" => media::request(&mut args),
            "browser.watch" => watch::request(&mut args),
            "browser.query" => {
                let nodes = if args.contains_key("depth") { 200 } else { 100 };
                args.insert("max_nodes".into(), json!(nodes));
                self.columns.clear();
                if let Some(columns) = args.remove("columns") {
                    let Value::Object(columns) = columns else {
                        return Err("columns must be an object of name and XPath");
                    };
                    let (names, paths): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
                    if names.iter().any(|name| name == "ref") {
                        return Err("every row has its ref already; give that column another name");
                    }
                    self.columns = names;
                    if !paths.is_empty() {
                        args.insert("columns".into(), json!(paths));
                    }
                }
            }
            // If the tab has moved on, the extension answers `conflict`.
            "browser.batch" | "browser.edit" => {
                edit::scope(&mut args)?;
                act::request(&mut args);
                if let Some(edits) = args.get_mut("edits").and_then(Value::as_array_mut) {
                    edit::request(edits);
                }
                args.insert("nav_seq".into(), json!(nav_seq));
            }
            "browser.history" => {
                for (hours, field) in [("from_hours_ago", "start_ms"), ("to_hours_ago", "end_ms")] {
                    if let Some(hours) = args.remove(hours) {
                        let hours = hours
                            .as_u64()
                            .ok_or("from_hours_ago and to_hours_ago must be whole numbers")?;
                        args.insert(field.into(), json!(self.hours_ago(hours)));
                    }
                }
                // Checked here so that nobody approves a search that then fails.
                let from = args.get("start_ms").and_then(Value::as_u64).unwrap_or(0);
                let to = args.get("end_ms").and_then(Value::as_u64);
                if to.is_some_and(|to| from > to) {
                    return Err("from_hours_ago must be the larger number");
                }
            }
            _ if CARD_EACH_TIME.contains(&capability) => {
                if capability == "browser.add_script" {
                    script::check(&args)?;
                }
                args.insert("nav_seq".into(), json!(nav_seq));
                let summary = args.get("summary").and_then(Value::as_str);
                let summary = clip(summary.unwrap_or(""), MAX_SUMMARY_BYTES).to_owned();
                args.insert("summary".into(), json!(summary));
            }
            _ => {}
        }
        Ok(Value::Object(args))
    }

    fn hours_ago(&self, hours: u64) -> u64 {
        let now = self.now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let ago = Duration::from_secs(hours.saturating_mul(3600));
        now.saturating_sub(ago).as_millis() as u64
    }

    /// Model-facing form of the app's answer. Only this module picks the keys;
    /// everything a page wrote goes under `untrusted_`.
    pub fn result(&mut self, capability: &str, raw: &Value) -> Value {
        if let Some(code) = raw.get("error") {
            return json!({"error": error_code(code), "note": advice(capability, code)});
        }
        self.hints.said(capability, raw);
        match capability {
            "browser.open" => {
                let mut out = self.page(raw);
                self.hints.opened(&mut out, raw);
                out
            }
            "browser.snapshot" => self.page(raw),
            "browser.use_open_tab" | "browser.continue_tab" => {
                let mut out = self.page(raw);
                if raw["owned"] == false {
                    self.persons.extend(raw["tab_id"].as_u64());
                    out["persons_own_tab"] = json!(true);
                }
                if let Some(attention) = attention::shown(&raw["attention"]) {
                    out["attention"] = attention;
                }
                let others: Vec<Value> = raw["others"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(listed)
                    .collect();
                if !others.is_empty() {
                    out["other_tabs"] = json!(others);
                }
                out
            }
            "browser.edit" => {
                let mut out = self.page(&raw["snapshot"]);
                edit::outcome(raw, &mut out);
                self.hints.edited(&mut out);
                out
            }
            "browser.batch" => {
                let mut out = self.page(&raw["snapshot"]);
                out["completed_steps"] = json!(raw["completed"].as_u64());
                out["stopped_because"] = json!(
                    ["done", "error", "dialog", "navigated"]
                        .into_iter()
                        .find(|stop| raw["stop"] == *stop)
                );
                if let Some(reason) = raw["reason"].as_str() {
                    out["reason"] = json!(edit::reason_code(reason));
                }
                let opened: Vec<Value> = raw["opened"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|tab| self.opened(tab))
                    .collect();
                if !opened.is_empty() {
                    out["opened_tabs"] = json!(opened);
                }
                prompt::go_on(&mut out);
                self.hints.acted(&mut out);
                out
            }
            TASK => {
                self.read_page = true;
                json!({"untrusted_text": clip(raw["answer"].as_str().unwrap_or(""), MAX_PAGE_BYTES)})
            }
            "browser.extract" => {
                self.read_page = true;
                if let Some(out) = self.reading.result(raw) {
                    // Text-only extraction exposes no refs. Keep their navigation
                    // bound to the last ref-bearing page, so old refs still conflict.
                    return out;
                }
                let text = clip(raw["text"].as_str().unwrap_or(""), MAX_PAGE_BYTES);
                let mut out = json!({
                    "tab_id": raw["tab_id"].as_u64(),
                    "untrusted_text": text,
                    "truncated": raw["truncated"] == true,
                });
                if let Some(note) = self.hints.text(text).filter(|_| self.queries) {
                    out["note"] = json!(note);
                }
                out
            }
            "browser.query" => {
                let rows = self.matches(raw);
                let mut out = self.page(raw);
                if let Some(out) = out.as_object_mut() {
                    out.remove("untrusted_page");
                }
                if let Some(value) = raw["value"].as_str() {
                    out["untrusted_value"] = json!(clip(value, 4096));
                    return out;
                }
                let (text, cut) = matches::render(&rows, !self.columns.is_empty());
                out["matched"] = json!(raw["matched"].as_u64());
                out["untrusted_matches"] = json!(text);
                out["truncated"] = json!(cut || raw["truncated"] == true);
                if rows.is_empty() {
                    out["note"] = json!(hints::NO_MATCH);
                }
                out
            }
            "browser.kept" => self.list(raw, "kept", true, edit::kept_row),
            "browser.list_tabs"
            | "browser.arrange_tabs"
            | "browser.media"
            | "browser.watch"
            | "browser.watches" => {
                self.read_page = true;
                match capability {
                    "browser.media" => media::result(raw),
                    "browser.watch" | "browser.watches" => watch::result(capability, raw),
                    _ => tabs::result(capability, raw),
                }
            }
            "browser.picture" => {
                self.read_page = true;
                let (about, picture) = media::picture(raw);
                self.pictures.extend(picture);
                about
            }
            "browser.save_text" => media::saved(raw),
            "browser.load_more" => hints::loaded(raw),
            "browser.print" | "browser.aloud" => {
                if capability == "browser.print" {
                    self.hints.kept(); // The extension leaves that tab open.
                }
                output::result(capability, raw)
            }
            "browser.downloads" => self.list(raw, "downloads", true, |row| {
                let state = ["in_progress", "complete", "interrupted"]
                    .into_iter()
                    .find(|state| row["state"] == *state);
                json!({
                    "file": text(row, "filename", 256),
                    "url": text(row, "url", 2048),
                    "state": state,
                    "bytes_received": row["bytes_received"].as_u64(),
                    "total_bytes": row["total_bytes"].as_u64(),
                    "needs_person": row["needs_person"] == true,
                })
            }),
            "browser.bookmarks" => self.list(
                raw,
                "bookmarks",
                false,
                |row| json!({"title": text(row, "title", 256), "url": text(row, "url", 2048)}),
            ),
            "browser.history" => self.list(raw, "visits", false, |row| {
                json!({
                    "title": text(row, "title", 256),
                    "url": text(row, "url", 2048),
                    "last_visit": local_time(&row["last_visit_ms"]),
                })
            }),
            "browser.cookies" => self.list(raw, "cookies", false, |row| {
                json!({
                    "name": text(row, "name", 128),
                    "domain": text(row, "domain", 254),
                    "expires": local_time(&row["expires_ms"]),
                    "secure": row["secure"] == true,
                    "http_only": row["http_only"] == true,
                })
            }),
            "browser.start_download" => {
                json!({"ok": true, "note": "Started. chrome_downloads shows whether it has finished; it goes on after you answer."})
            }
            "browser.add_script" => {
                self.read_page = true;
                let mut out = script::result(raw);
                self.hints.scripted(&mut out);
                out
            }
            "browser.attach_file" => {
                self.read_page = true;
                attach::result(raw)
            }
            "browser.delete_cookies" => {
                json!({"ok": true, "note": "Chrome does not say whether each name existed."})
            }
            "browser.keep" => {
                self.hints.kept();
                json!({"ok": true})
            }
            _ => json!({"ok": true}),
        }
    }

    /// What a query matched, with the names that were asked for on its columns.
    fn matches(&self, raw: &Value) -> Vec<Value> {
        let nodes = raw["nodes"].as_array().into_iter().flatten();
        nodes
            .map(|node| {
                let mut row = Map::new();
                if let Some(at) = node["ref"].as_str() {
                    row.insert("ref".into(), json!(at));
                }
                if let Some(cells) = node["cells"].as_array() {
                    let cells = cells.iter().cloned();
                    row.extend(self.columns.iter().cloned().zip(cells));
                    return Value::Object(row);
                }
                for key in ["tag", "text", "depth", "more"] {
                    row.insert(key.into(), node[key].clone());
                }
                let attrs = node["attrs"].as_array().into_iter().flatten();
                let attrs: Map<String, Value> = attrs
                    .filter_map(|a| Some((a["name"].as_str()?.to_owned(), a["value"].clone())))
                    .collect();
                row.insert("attrs".into(), json!(attrs));
                Value::Object(row)
            })
            .collect()
    }

    /// Rows that fit in `MAX_LIST_BYTES`. Sites wrote most of this text, so it
    /// counts as reading a page.
    fn list(
        &mut self,
        raw: &Value,
        field: &str,
        oldest_first: bool,
        row: impl Fn(&Value) -> Value,
    ) -> Value {
        self.read_page = true;
        let mut rows: Vec<&Value> = raw[field].as_array().into_iter().flatten().collect();
        if oldest_first {
            rows.reverse(); // So that a cut drops the oldest.
        }
        let (mut kept, mut bytes) = (Vec::new(), 0);
        for row in rows.iter().copied().map(row) {
            bytes += row.to_string().len();
            if bytes > MAX_LIST_BYTES {
                break;
            }
            kept.push(row);
        }
        let truncated = raw["truncated"] == true || kept.len() < rows.len();
        json!({format!("untrusted_{field}"): kept, "truncated": truncated})
    }

    /// A tab that a step opened. The model has seen no page of it yet, so it
    /// starts at a number that only a snapshot can make usable for steps.
    fn opened(&mut self, tab: &Value) -> Option<Value> {
        self.tabs.entry(tab["tab_id"].as_u64()?).or_insert(0);
        listed(tab)
    }

    fn page(&mut self, page: &Value) -> Value {
        self.read_page = true;
        if let (Some(tab), Some(nav)) = (page["tab_id"].as_u64(), page["nav_seq"].as_u64()) {
            self.tabs.insert(tab, nav);
        }
        let (shown, cut) = render(page, self.queries);
        self.hints.shows(page, cut);
        let mut out = json!({
            "tab_id": page["tab_id"].as_u64(),
            "untrusted_url": clip(page["url"].as_str().unwrap_or(""), 2048),
            "untrusted_title": clip(page["title"].as_str().unwrap_or(""), 256),
            "untrusted_page": shown,
        });
        edit::changes(page, &mut out);
        if let Some(note) = hints::table(page).filter(|_| self.queries) {
            out["note"] = json!(note);
        }
        out
    }
}

fn extra_advice(capability: &str, code: &str) -> Option<&'static str> {
    media::advice(capability, code)
        .or_else(|| watch::advice(capability, code))
        .or_else(|| output::advice(capability, code))
}

fn listed(tab: &Value) -> Option<Value> {
    Some(json!({
        "tab_id": tab["tab_id"].as_u64()?,
        "untrusted_url": text(tab, "url", 2048),
        "untrusted_title": text(tab, "title", 256),
    }))
}

fn text<'a>(row: &'a Value, key: &str, bytes: usize) -> &'a str {
    clip(row[key].as_str().unwrap_or(""), bytes)
}

fn local_time(ms: &Value) -> Option<String> {
    let at = UNIX_EPOCH.checked_add(Duration::from_millis(ms.as_u64()?))?;
    super::local_time(at, c"%a %Y-%m-%d %H:%M")
}

/// A closed list, so an error can't carry page text into the prompt.
fn error_code(code: &Value) -> &'static str {
    const CODES: [&str; 25] = [
        MAY_HAVE_ACTED,
        ONE_TASK,
        "tab_lost",
        "declined",
        "turned_off",
        "after_page",
        "not_listed",
        "not_a_web_page",
        "not_permitted_in_chrome",
        "partly_deleted",
        "not_sent",
        "site_not_allowed",
        "site_blocked",
        "extension_outdated",
        "permission_denied",
        "not_connected",
        "cancelled",
        "conflict",
        "unavailable",
        "deadline_exceeded",
        "invalid_argument",
        "resource_exhausted",
        "unsupported",
        "not_found",
        "internal",
    ];
    blocked::code(code)
        .into_iter()
        .chain(CODES)
        .find(|known| code == known)
        .unwrap_or("failed")
}
fn advice(capability: &str, code: &Value) -> &'static str {
    if let Some(note) = blocked::advice(capability, error_code(code)) {
        return note;
    }
    match (error_code(code), capability) {
        ("site_not_allowed", _) => {
            "The person lets Softmax use only sites they choose, and this is not one. Tell them to add it in Softmax Settings, under Connected Apps, then ask again."
        }
        ("site_blocked", _) => {
            "The person blocked this site in Softmax Settings. Say so, and do not suggest another way in."
        }
        ("extension_outdated", _) => {
            "The Softmax extension in Chrome is too old for this app. Tell the person to update it, then ask again."
        }
        ("not_connected", _) => {
            "Chrome is not connected to Softmax. Tell the person to open Chrome and install the Softmax extension; Softmax Settings, under Connected Apps, shows the state."
        }
        ("cancelled", _) => "The person or the app stopped this. Stop working and say so.",
        ("tab_lost", _) => "That tab can no longer be used. Open the page again without tab_id.",
        (code, "browser.add_script") if script::advice(capability, code).is_some() => {
            script::advice(capability, code).unwrap_or_default()
        }
        (code, "browser.attach_file") if attach::advice(capability, code).is_some() => {
            attach::advice(capability, code).unwrap_or_default()
        }
        ("declined", _) => {
            "The person said no, or did not answer the card. Do not ask for this again in this task."
        }
        ("turned_off", _) => {
            "The extension refused because something is switched off, but this older response does not identify which switch. Say that you cannot tell which; do not invent an open-tab access setting or claim a site permission will fix it."
        }
        ("not_permitted_in_chrome", _) => {
            "Chrome does not let Softmax use this site yet. Tell the person to open the Softmax extension's setup page in Chrome, and allow all sites or this one."
        }
        (code, _) if extra_advice(capability, code).is_some() => {
            extra_advice(capability, code).unwrap_or_default()
        }
        (code, "browser.list_tabs" | "browser.arrange_tabs") if tabs::advice(code).is_some() => {
            tabs::advice(code).unwrap_or_default()
        }
        ("after_page", _) => {
            "Chrome was already used in this turn, so the person's open tab is off limits until they ask again. If you need it, say so."
        }
        // The extension also checks the page that the steps led to.
        ("not_a_web_page", "browser.batch" | "browser.edit") => {
            "Some steps may have run, and the tab now shows a page that no extension can see. Say so, and do not repeat them."
        }
        ("not_a_web_page", _) => {
            "Chrome lets no extension see this page: it is one of Chrome's own pages, a new tab or the Chrome Web Store. Trying again won't help, so don't offer to. If the request needs another website, open that. Otherwise say why you can't see the page."
        }
        ("not_found", "browser.use_open_tab") => "There is no open tab in Chrome to use. Say so.",
        ("not_found", "browser.continue_tab") => {
            "No tab from an earlier request can be used: it was closed, moved or went to another site, or it is the person's own and Chrome was already used in this turn. Open the page again if you know its address, or ask."
        }
        ("conflict", "browser.use_open_tab" | "browser.continue_tab") => {
            "The page changed while it was being read. Try once more."
        }
        (MAY_HAVE_ACTED, _) => {
            "The task ended early, after a step such as sending, buying or deleting was asked for. That step may have happened. Say so, and that they should check before asking again. Never say that it did not happen."
        }
        (ONE_TASK, _) => {
            "Only one Chrome task is possible for each request. Answer with what the first one gave. If something is left to do, say what, so that the person can ask for it."
        }
        ("not_sent", _) => {
            "Not done: the app stopped answering, or too little of this turn is left. Say so. The person can ask again."
        }
        ("deadline_exceeded", capability) if may_ask(capability) => {
            "No answer came in time. If a card is still open, this may yet happen, so say that you do not know the outcome."
        }
        ("invalid_argument", "browser.add_bookmark") => {
            "The title must be 1 to 96 bytes of plain text, and the address http or https."
        }
        ("invalid_argument", "browser.bookmarks" | "browser.history") => {
            "The query must be 1 to 128 bytes."
        }
        ("invalid_argument", "browser.cookies" | "browser.delete_cookies") => {
            "origin must be the site alone with no slash at the end. Give 1 to 8 names, exactly as chrome_cookies lists them. Long names may need separate calls."
        }
        ("invalid_argument", "browser.query") => {
            "The XPath is not valid, or longer than 1024 bytes. This is XPath 1.0: no matches(), ends-with(), current(), regular expressions or CSS selectors. For several facts, send several short ones. Put text in quotes. columns takes 1 to 12, depth is 0 to 8."
        }
        ("resource_exhausted", "browser.query") => {
            "That expression would take too long on this page. Search once with //, then narrow it with plain steps, or start from a ref."
        }
        ("not_found" | "conflict", "browser.query") => {
            "The page has changed. Take a snapshot, then use its refs."
        }
        ("conflict", capability) if CARD_EACH_TIME.contains(&capability) => {
            "The tab has moved on. Take a snapshot, then try once more."
        }
        ("unavailable", "browser.use_open_tab" | "browser.continue_tab") => {
            "This page can't be read right now. It may not have loaded. Try once more now, without asking. If it fails again, say so and suggest reloading the page."
        }
        ("unsupported", "browser.use_open_tab" | "browser.continue_tab") => {
            "This page is in a window without tabs, such as a pop-up or an installed web app, and Softmax works only in normal Chrome windows. Tell the person to open it in one, then ask again."
        }
        ("internal" | "failed", "browser.use_open_tab" | "browser.continue_tab") => {
            "Reading the tab failed. Try once more now, without asking. If it fails again, say that you could not read the page."
        }
        ("partly_deleted", _) => {
            "Chrome kept at least one of these cookies. Any others were deleted."
        }
        ("deadline_exceeded", "browser.open" | "browser.keep" | "browser.close") => {
            "No answer came in time, so this may or may not have happened."
        }
        ("invalid_argument", "browser.edit") => {
            "An edit has a missing, extra or too long field. Limits: 20 edits; 256 refs or items; css 16384 bytes, or 2048 for style; html 32768; text 4096."
        }
        ("not_found" | "invalid_argument", "browser.kept") => {
            "Take the id from chrome_kept with action list."
        }
        ("permission_denied", "browser.kept") => {
            "That site is marked sensitive or blocked, so its edits stay off. Say so."
        }
        (_, "browser.edit") => {
            "Some edits may have been made. Take a snapshot before you try again."
        }
        (_, "browser.batch") => "Some steps may have run. Take a snapshot before you try again.",
        _ => "",
    }
}

pub fn clip(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The page as the model reads it, and whether some of it is left out.
fn render(page: &Value, queries: bool) -> (String, bool) {
    let nodes = page["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    let mut out = String::new();
    let mut shown = 0;
    for node in nodes {
        let name = node["name"].as_str().unwrap_or("");
        let interactive = node["interactive"] == true;
        if name.is_empty() && !interactive {
            shown += 1;
            continue;
        }
        let mut line = if interactive {
            format!("[{}] ", node["ref"].as_str().unwrap_or(""))
        } else {
            "- ".to_owned()
        };
        // JSON quoting keeps page text on one line, so it can't forge a control.
        line += &format!(
            "{} {}",
            json!(node["role"].as_str().unwrap_or("")),
            json!(name)
        );
        line += match node["checked"].as_str() {
            Some("true") => " [x]",
            Some("false") => " [ ]",
            Some("mixed") => " [-]",
            _ => "",
        };
        if let Some(value) = node["value"].as_str().filter(|v| !v.is_empty()) {
            line += &format!(" value={}", json!(value));
        }
        if node["disabled"] == true {
            line += " (disabled)";
        }
        line.push('\n');
        if out.len() + line.len() > MAX_PAGE_BYTES {
            break;
        }
        out += &line;
        shown += 1;
    }
    let cut = shown < nodes.len() || page["truncated"] == true;
    if cut {
        out += if queries {
            "(more of the page is not shown; use chrome_query, or chrome_snapshot with a query)\n"
        } else {
            "(more of the page is not shown; use chrome_snapshot with a query)\n"
        };
    }
    (out, cut)
}

/// Replace all but the newest page views, so a long task stays within budget.
/// `pages` holds the message index of every page view so far.
pub fn trim(messages: &mut [Value], pages: &mut Vec<usize>) {
    let size = |messages: &[Value], pages: &[usize]| -> usize {
        let content = |index: &usize| messages[*index]["content"].as_str().map_or(0, str::len);
        pages.iter().map(content).sum()
    };
    while pages.len() > KEPT_PAGES && size(messages, pages) > KEPT_PAGES * MAX_PAGE_BYTES {
        let index = pages.remove(0);
        let old: Value = messages[index]["content"]
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        let mut kept = Map::new();
        for key in [
            "tab_id",
            "untrusted_url",
            "completed_steps",
            "stopped_because",
            "opened_tabs",
            "persons_own_tab",
            "other_tabs",
            "moved_on",
        ] {
            if let Some(value) = old.get(key) {
                kept.insert(key.into(), value.clone());
            }
        }
        kept.insert("note".into(), json!("older page view removed"));
        messages[index]["content"] = json!(Value::Object(kept).to_string());
    }
}

/// Whether the person named Chrome or their tabs in this request. It then goes to the
/// Computer planner even when another app, such as Minecraft, is in front.
pub fn names_chrome(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        ["chrome", "browser", "tabs"]
            .iter()
            .any(|name| word.eq_ignore_ascii_case(name))
    })
}
