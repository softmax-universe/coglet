//! Reminders that come with a result, at the moment they matter. The same rules in the
//! prompt were read and forgotten in live runs.
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashSet};

pub const NO_MATCH: &str = "Nothing matched in what the page has loaded. Try a looser expression, such as contains(., 'word'), or outline the page with //body and depth 3. Before you say that something is not there: a list may load more when you scroll down with chrome_act, and other pages of it, such as Next, were not searched. Parts in another site's frame can't be seen.";
const SAME_PAGE: &str = "This shows the same as a page you have already read. If you made up this address, it does not work here: press the page's own link instead, such as Next, with chrome_act.";
const NOT_KEPT: &str = "This tab closes when you finish, and edits that are not kept go with it. If the person should see it, call chrome_keep with why \"result\".";
const COMES_BACK: &str = "This tab closes when you finish. The edits come back when the person opens that page. If they should see it now, call chrome_keep with why \"result\".";
const SCRIPT_GOES: &str = "This tab closes when you finish, and what the script added goes with it. So call chrome_keep with why \"result\", and take a chrome_snapshot to see what the page shows now.";
const COUNT: &str =
    "To add up, compare, sort or count these rows, run chrome_code. Do not do it in your head.";

#[derive(Default)]
pub struct Hints {
    pages: HashSet<String>,
    /// Tabs that a tool call opened and none has kept.
    closing: BTreeSet<u64>,
    /// What the running call is about.
    tab: Option<u64>,
    /// Addresses that were asked for, to tell a second look from a guess.
    asked: HashSet<String>,
    again: bool,
    /// The running edit also has them come back on later visits.
    stored: bool,
}

impl Hints {
    pub fn asked(&mut self, capability: &str, args: &Map<String, Value>) {
        self.tab = args.get("tab_id").and_then(Value::as_u64);
        self.stored = capability == "browser.edit"
            && args
                .get("edits")
                .and_then(Value::as_array)
                .is_some_and(|edits| edits.last().is_some_and(|edit| edit["kind"] == "keep"));
        if capability == "browser.open" {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            self.again = !self.asked.insert(url);
        }
    }

    pub fn opened(&mut self, out: &mut Value) {
        // Another address in a tab that was kept leaves it kept.
        if self.tab.is_none() {
            self.closing.extend(out["tab_id"].as_u64());
        }
        let page = out["untrusted_page"].as_str().unwrap_or("");
        if !page.is_empty() && !self.pages.insert(page.to_owned()) && !self.again {
            out["note"] = json!(SAME_PAGE);
        }
    }

    pub fn kept(&mut self) {
        if let Some(tab) = self.tab {
            self.closing.remove(&tab);
        }
    }

    pub fn edited(&self, out: &mut Value) {
        let closing = out["tab_id"]
            .as_u64()
            .is_some_and(|tab| self.closing.contains(&tab));
        if closing && out["note"].is_null() {
            out["note"] = json!(if self.stored && out["stopped_because"] == "done" {
                COMES_BACK
            } else {
                NOT_KEPT
            });
        }
    }

    pub fn scripted(&self, out: &mut Value) {
        if self.tab.is_some_and(|tab| self.closing.contains(&tab)) {
            out["note"] = json!(SCRIPT_GOES);
        }
    }
}

/// `text` is an extract: tables have cells between tabs, and lists of links an address.
pub fn rows(text: &str) -> Option<&'static str> {
    (text
        .lines()
        .filter(|line| line.contains('\t') && !line.contains("\thttp"))
        .count()
        > 5)
    .then_some(COUNT)
}
