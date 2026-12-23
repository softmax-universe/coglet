//! Reminders that come with a result, at the moment they matter. The same rules in the
//! prompt were read and forgotten in live runs.
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};

pub const NO_MATCH: &str = "Nothing matched in what the page has loaded. Try a looser expression, such as contains(., 'word'), or outline the page with //body and depth 3. Before you say that something is not there: a list may load more when you scroll down with chrome_act, and other pages of it, such as Next, were not searched. Parts in another site's frame can't be seen.";
const SAME_PAGE: &str = "This shows the same as a page you have already read. If you made up this address, it does not work here: press the page's own link instead, such as Next, with chrome_act.";
const NOT_KEPT: &str = "This tab closes when you finish, and the edits with it. If the person should see it, call chrome_keep with why \"result\".";
const COUNT: &str =
    "To add up, compare, sort or count these rows, run chrome_code. Do not do it in your head.";

#[derive(Default)]
pub struct Hints {
    pages: HashSet<String>,
    /// Tabs that a tool call opened and none has kept.
    closing: BTreeSet<u64>,
}

impl Hints {
    pub fn opened(&mut self, out: &mut Value) {
        self.closing.extend(out["tab_id"].as_u64());
        let page = out["untrusted_page"].as_str().unwrap_or("");
        if !page.is_empty() && !self.pages.insert(page.to_owned()) {
            out["note"] = json!(SAME_PAGE);
        }
    }

    pub fn kept(&mut self, tab: &Value) {
        if let Some(tab) = tab.as_u64() {
            self.closing.remove(&tab);
        }
    }

    pub fn edited(&self, out: &mut Value) {
        let closing = out["tab_id"]
            .as_u64()
            .is_some_and(|tab| self.closing.contains(&tab));
        if closing && out["note"].is_null() {
            out["note"] = json!(NOT_KEPT);
        }
    }
}

/// `text` is an extract: only tables have cells between tabs.
pub fn rows(text: &str) -> Option<&'static str> {
    (text.lines().filter(|line| line.contains('\t')).count() > 5).then_some(COUNT)
}
