//! Reminders that come with a result, at the moment they matter. The same rules in the
//! prompt were read and forgotten in live runs.
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const NO_MATCH: &str = "Nothing matched in what the page has loaded, which may be only the start of it. If it is a list or feed, call chrome_load_more now and look again. Otherwise try a looser expression, such as contains(., 'word'), or outline the page with //body and depth 3. Other pages of a list, such as Next, were not searched either. Parts in another site's frame can't be seen.";
const SAME_PAGE: &str = "This is the same page that you have already read, not a new one. The address was a guess that this site ignores, so nothing past the first page has been read yet. Go back to chrome_act and click the page's own link, such as Next.";
const TOO_OFTEN: &str = "You have opened this address three times or more, and it says the same each time. For the next page of a list, click the page's own link, such as Next, with chrome_act in this tab. Otherwise answer from what you have.";
pub const CUT: &str = "that address is not complete: the part after ? is left out of lists of links. Press the link itself with chrome_act";
const NOT_KEPT: &str = "This tab closes when you finish, and edits that are not kept go with it. If the person should see it, call chrome_keep with why \"result\".";
const COMES_BACK: &str = "This tab closes when you finish. The edits come back when the person opens that page. If they should see it now, call chrome_keep with why \"result\".";
const SCRIPT_GOES: &str = "This tab closes when you finish, and what the script added goes with it. So call chrome_keep with why \"result\", and take a chrome_snapshot to see what the page shows now.";
const MOVED: &str = "Compare the page below with the request before you say that it is done. A heading moves without what stands under it, so move those parts too. If something is there twice now and they did not ask for that, or a new part should have replaced an old one, take the old one out.";
const STOPPED: &str = "Not every step worked. completed_steps says how many ran. If that is all of them, a file that they would have saved was refused. Steps that send, buy or delete are always refused here; a search is not. Look at the page, then do what is left without the refused step.";
const UNCHANGED: &str = "The page reads the same as before these steps. It may still be changing, so take one chrome_snapshot before you press anything else. A panel that you closed can still have its text here. If the page is still the same, compare its own words with the request: the button may lead the other way, so try the one for the other direction. Do not press the same one again just to be sure. If you can't see the result, say what you pressed and that you could not see it.";
const ONE_PAGE: &str = "If what was asked for is in this text, or they asked only about this page, answer. Otherwise do not say yet that it is missing, because this is only one page as far as it has loaded. If it is a list or feed, call chrome_load_more now and read again. If not, open the two or three links of the page that may lead there, and the likely ones on the pages behind them.";
const BEGAN: &str = "If the question is when something was first there: a page that mentions it is no proof that it began there, and a change to it says that it is older. Then open the older entries too before you answer.";
pub const MADE_UP: &str = "No page has shown these numbered addresses. If you counted them up yourself, some may be missing, and others may be the wrong ones. Then get the real ones with extract(tab, \"links\") and run it again before you answer.";
pub const BY_WORDS: &str = "If the script chose items by fixed words, it may have missed those that say it another way, and taken some that say the opposite. For what a message or text means, print the text of each one and choose by reading it.";
const COUNT: &str = "To add up, compare, sort or count these rows, run chrome_code. Do not do it in your head. Pick the rows by what they mean, not by a word that they contain, and name them in your answer.";

/// From here on nothing more is kept of what pages said, and no address is a guess.
const ENOUGH: usize = 1 << 20;

#[derive(Default)]
pub struct Hints {
    pages: HashSet<String>,
    /// Addresses of the pages that the model or a script has seen.
    read: HashSet<String>,
    /// Tabs that a tool call opened and none has kept.
    closing: BTreeSet<u64>,
    /// What the running call is about.
    tab: Option<u64>,
    /// The address that is being opened, and how often each one has been, to tell a second
    /// look from a guess.
    asked: String,
    loads: HashMap<String, u32>,
    /// What each tab showed last, whether the newest page is the same again, and the first
    /// of the running steps that should have changed it.
    shown: HashMap<u64, String>,
    same: bool,
    press: Option<u64>,
    /// The running call asked only for a part of the page.
    part: bool,
    /// What the request and the pages said, to tell an address that was read from a guess,
    /// and how many of each kind of guess were opened.
    said: String,
    guesses: HashMap<String, HashSet<String>>,
    /// The request is about when something began.
    began: bool,
    /// The running edit also has them come back on later visits.
    stored: bool,
    /// The running edit puts parts in another place, or new ones in.
    moves: bool,
}

impl Hints {
    pub fn request(&mut self, text: &str) {
        const PAST: [&str; 6] = [
            "when did",
            "when was",
            "when were",
            "since when",
            "version",
            "release",
        ];
        const BEGIN: [&str; 6] = ["introduc", "launch", "first", "start", "began", "since"];
        self.said.push_str(text);
        let text = text.to_lowercase();
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        self.began = PAST.iter().any(|words| text.contains(words))
            && words.any(|word| {
                ["add", "adds", "added"].contains(&word)
                    || BEGIN.iter().any(|begin| word.starts_with(begin))
            });
    }

    pub fn asked(&mut self, capability: &str, args: &Map<String, Value>) {
        self.tab = args.get("tab_id").and_then(Value::as_u64);
        self.part = capability == "browser.query" || args.contains_key("query");
        self.stored = capability == "browser.edit"
            && args
                .get("edits")
                .and_then(Value::as_array)
                .is_some_and(|edits| edits.last().is_some_and(|edit| edit["kind"] == "keep"));
        let edits = args.get("edits").and_then(Value::as_array);
        self.moves = edits
            .into_iter()
            .flatten()
            .any(|edit| ["move", "copy", "insert"].contains(&edit["kind"].as_str().unwrap_or("")));
        let steps = args.get("steps").and_then(Value::as_array);
        // Typing fails by itself when the text does not arrive.
        let press = steps.into_iter().flatten().position(|step| {
            ["click", "check", "select"].contains(&step["kind"].as_str().unwrap_or(""))
        });
        self.press = press.map(|at| at as u64);
        if capability == "browser.open" {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            self.guess(&url);
            self.asked = url;
        }
    }

    /// What came before the request.
    pub fn recall(&mut self, text: &str) {
        self.said.push_str(text);
    }

    pub fn said(&mut self, capability: &str, raw: &Value) {
        if self.said.len() < ENOUGH && capability != "browser.picture" {
            self.said.push_str(&raw.to_string());
        }
    }

    /// Addresses such as /mail/1 and /mail/2 are often counted up, and off by one.
    /// Others, such as a search or a well-known page, may well be right.
    fn guess(&mut self, url: &str) {
        let path = url.splitn(4, '/').nth(3).unwrap_or("");
        if path.contains(|c: char| c.is_ascii_digit()) && !self.was_said(url) {
            let shape = url.replace(|c: char| c.is_ascii_digit(), "");
            self.guesses
                .entry(shape)
                .or_default()
                .insert(url.to_owned());
        }
    }

    /// Whether the running script opened three or more of one kind.
    pub fn guessed(&self) -> bool {
        self.guesses.values().any(|urls| urls.len() > 2)
    }

    pub fn script(&mut self) {
        self.guesses.clear();
    }

    /// Lists of links leave out what comes after a question mark.
    fn was_said(&self, url: &str) -> bool {
        let url = url.split(['?', '#']).next().unwrap_or("");
        let path = url.splitn(4, '/').nth(3).unwrap_or("");
        path.is_empty() || self.said.len() >= ENOUGH || self.said.contains(&format!("/{path}"))
    }

    /// Links whose address goes on after a question mark are listed without that part.
    pub fn cut_address(&self, args: &Map<String, Value>) -> bool {
        let url = args.get("url").and_then(Value::as_str);
        url.is_some_and(|url| url.ends_with("?\u{2026}"))
    }

    pub fn opened(&mut self, out: &mut Value, raw: &Value) {
        // Another address in a tab that was kept leaves it kept.
        if self.tab.is_none() {
            self.closing.extend(out["tab_id"].as_u64());
        }
        let page = out["untrusted_page"].as_str().unwrap_or("");
        let fresh = page.is_empty() || self.pages.insert(page.to_owned());
        let times = self.loads.entry(self.asked.clone()).or_default();
        *times += 1;
        let note = match *times {
            _ if fresh => "",
            0 | 1 => SAME_PAGE,
            2 => "",
            _ => TOO_OFTEN,
        };
        let read = self.pages.len();
        let many = (fresh && read >= 5).then(|| format!("You have opened {read} different pages. Before you answer about them, decide for each one, by name, whether it fits the request, and leave out none that does."));
        let next = next_link(raw).map(|at| format!("The link to the next page of this list is {at}. If the answer may be further on, click it with chrome_act in this tab, and again on each page after it. Addresses that you make up do not work."));
        let note = [
            note,
            many.as_deref().unwrap_or(""),
            next.as_deref().unwrap_or(""),
        ]
        .join(" ");
        if !note.trim().is_empty() {
            out["note"] = json!(note.trim());
        } else if self.began && (out["note"].is_null() || out["note"] == COUNT) {
            out["note"] = json!(BEGAN);
        }
    }

    /// Every page that the model gets to see goes through here. `cut` is one with more
    /// than it was shown: what changed may be further down.
    /// Refs are left out: a page that draws its buttons again gives them new ones.
    pub fn shows(&mut self, page: &Value, cut: bool) {
        self.same = false;
        self.read.extend(page["url"].as_str().map(str::to_owned));
        if self.part {
            return;
        }
        let tab = page["tab_id"].as_u64().unwrap_or(0);
        if cut {
            self.shown.remove(&tab);
            return;
        }
        let mut nodes = page["nodes"].clone();
        for node in nodes.as_array_mut().into_iter().flatten() {
            node.as_object_mut().map(|node| node.remove("ref"));
        }
        let text = format!("{} {} {nodes}", page["url"], page["title"]);
        self.same = self.shown.insert(tab, text.clone()) == Some(text);
    }

    pub fn acted(&self, out: &mut Value) {
        if out["stopped_because"] == "error" {
            out["note"] = json!(STOPPED);
        } else if ["done", "navigated"]
            .iter()
            .any(|stop| out["stopped_because"] == *stop)
            && self.same
            && self
                .press
                .is_some_and(|at| out["completed_steps"].as_u64() > Some(at))
            && out["opened_tabs"].is_null()
        {
            out["note"] = json!(UNCHANGED);
        } else if self.began && (out["note"].is_null() || out["note"] == COUNT) {
            out["note"] = json!(BEGAN);
        }
    }

    /// For the text of a page. Live runs ended with "it is not on this page" after one.
    pub fn text(&self, text: &str) -> Option<&'static str> {
        rows(text).or_else(|| (self.read.len() < 3).then_some(ONE_PAGE))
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
        if closing && (out["note"].is_null() || out["note"] == COUNT) {
            out["note"] = json!(if self.stored && out["stopped_because"] == "done" {
                COMES_BACK
            } else {
                NOT_KEPT
            });
        }
        if self.moves && out["stopped_because"] == "done" {
            let note = out["note"].as_str().unwrap_or("");
            out["note"] = json!(format!("{MOVED} {note}").trim_end());
        }
    }

    pub fn scripted(&mut self, out: &mut Value) {
        self.tab.map(|tab| self.shown.remove(&tab));
        if self.tab.is_some_and(|tab| self.closing.contains(&tab)) {
            out["note"] = json!(SCRIPT_GOES);
        }
    }
}

/// The ref of the page's own link to the next page. Only the ref goes into the note,
/// never a word of the page.
fn next_link(raw: &Value) -> Option<&str> {
    const NAMES: [&str; 8] = [
        "next",
        "next page",
        "next \u{203a}",
        "next \u{2192}",
        "next \u{bb}",
        "older posts",
        "more results",
        "older",
    ];
    raw["nodes"].as_array()?.iter().find_map(|node| {
        let name = node["name"].as_str()?.trim().to_lowercase();
        let at = node["ref"].as_str()?;
        let usable = node["interactive"] == true && node["disabled"] != true;
        let plain = at.len() < 12 && at.chars().all(|c| c.is_ascii_alphanumeric());
        (usable && node["role"] == "link" && plain && NAMES.contains(&name.as_str())).then_some(at)
    })
}

pub(super) fn tool(capability: &str) -> Option<(&'static str, &'static str, Value, Value)> {
    (capability == "browser.load_more").then(|| {
        (
            "chrome_load_more",
            "Scroll a page to its end again and again until its list has stopped growing. Use it before you say that something is not in a list or feed, or how many there are.",
            json!({"tab_id": {"type": "integer"}}),
            json!(["tab_id"]),
        )
    })
}

pub(super) fn loaded(raw: &Value) -> Value {
    let grew = raw["grew"].as_u64().unwrap_or(0) > 0;
    let note = match (grew, raw["more"] == true, raw["background"] == true) {
        _ if raw["swaps"] == true => {
            "This list keeps only the rows in view, so earlier ones are gone from the page. Go through it with small scroll steps of chrome_act, reading each time, or use the page's own search."
        }
        (_, true, _) => {
            "It was still growing after 12 seconds. Look in what there is, and call this again for more."
        }
        (true, ..) => {
            "More has loaded, and then nothing new for 5 seconds. Look again with chrome_query or chrome_snapshot. If the page names a larger number of items, or says that it is loading, call this again."
        }
        (false, _, true) => {
            "Nothing more loaded. The tab is in the background, where some lists do not grow. Say so if the person expects more."
        }
        (false, ..) => {
            "Scrolling brought nothing new in 5 seconds. The page may still have a link such as Next or a button such as Show more."
        }
    };
    json!({"tab_id": raw["tab_id"].as_u64(), "grew": grew, "note": note})
}

/// The same for a page: the lines of a PDF keep the tabs between the cells of a table.
/// Names on other pages can have the tabs of the page's source code.
pub fn table(page: &Value) -> Option<&'static str> {
    let nodes = page["nodes"].as_array().into_iter().flatten();
    let rows = nodes.filter(|node| {
        node["name"].as_str().is_some_and(|name| {
            (node["role"] == "row" && name.contains(" | "))
                || name.starts_with("page ") && name.contains('\t') && !name.contains('\n')
        })
    });
    (rows.count() > 3).then_some(COUNT)
}

/// `text` is an extract: tables have cells between tabs, and lists of links an address.
/// Even three rows were added up wrongly without a script.
fn rows(text: &str) -> Option<&'static str> {
    (text
        .lines()
        .filter(|line| line.contains('\t') && !line.contains("\thttp"))
        .count()
        > 3)
    .then_some(COUNT)
}

/// Whether a script looks for words in a text. XPath, which it writes in quotes, has a
/// function of the same name.
pub fn by_words(source: &str) -> bool {
    let (mut code, mut quote, mut escaped) = (String::new(), None, false);
    for c in source.chars() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '`' => quote = Some(c),
            None => code.push(c),
        }
    }
    let mut found = code
        .match_indices("contains(")
        .chain(code.match_indices("index_of("));
    found.any(|(at, _)| {
        let name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let before = code[..at].trim_end_matches(name);
        // `!seen.contains(url)` only leaves out what came before.
        !(before.ends_with('!') && code[..at].ends_with('.'))
    })
}
