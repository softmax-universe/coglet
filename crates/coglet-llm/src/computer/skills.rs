//! Written guidance for Chrome tasks, kept in the skill library (`coglet-skills`).
//! The prompt lists the skills that fit the request. The model reads one in full with
//! `read_skill` and looks for others with `find_skill`. The best page-edit skill
//! is included up front. Both tools are answered here and
//! never reach the app. Skills are text: they hold no code and grant nothing.
//!
//! `browser.pack.json` is a generated copy. Edit the skills in
<<<<<<< 7fc7904b1b18695c5303381f173902847adf80b1
//! softmax-universe/chromelet (`skills/browser/`): `scripts/chromelet.py` brings the
//! built pack here.
=======
//! softmax-universe/chromelet (`skills/browser/`), then copy its built pack
//! here. Base copy: chromelet a36e29bf31faa9285b3812cdb22a3214b7d333a7.
//! Public-copy amendment: page-edit recovery and narrow-target rules are authored
//! here; this is not a refresh from an externally maintained pack.
//! Local correction: `browser/select-items` reconciles existing selections for
//! exact requests and preserves them for explicitly additive requests; Gmail
//! delegates to it with the same rules. Keep these corrections when refreshing
//! the pack until the source includes them.
>>>>>>> c525579cae597caa7b9161f78d9422e181e9e23c
use coglet_skills::{MemStore, SearchRequest, SkillRecord, SkillsEngine};
use serde_json::{Value, json};

pub const PACK: &str = include_str!("browser.pack.json");
pub const TOOL: &str = "read_skill";
pub const FIND: &str = "find_skill";
/// Reads and searches allowed in a turn. They have their own limit, so they do not
/// use up the few rounds a turn has before it opens Chrome.
pub const READS: usize = 6;
/// The most skills listed in the prompt. The library is too long to list whole.
pub const LISTED: usize = MATCHED as usize + GENERAL.len();
/// Found by the words of the request; the rest of the list is `GENERAL`.
const MATCHED: u8 = 9;
const FOUND: u8 = 8;
/// Words in a request that may only make sense after the one before.
const SHORT: usize = 5;
/// Useful in most tasks, whatever the words of the request.
const GENERAL: [&str; 6] = [
    "browser/read-page",
    "browser/search-site",
    "browser/fill-form",
    "browser/submit-and-confirm",
    "browser/recover-step",
    "browser/use-context",
];

const INTRO: &str = r#"
- Skills are tested ways to do common browser tasks. Before a task that one of them covers, or when a step fails, read it with read_skill, then follow it. The list below holds the ones most likely to fit this request. If none does, look for one with find_skill, in English whatever language the person uses, before you say that something can't be done. Skills name the tools without chrome_, so act means chrome_act. There is no commit tool here: leave that step to the person, as above.
- If a skill and a tool result's note disagree, follow the note. cancelled means all browsing is over for this turn; tab_lost means only that tab is.
- This turn ends with your answer, so a question stops the work. Ask only for a detail that you can't find out or guess well and that can't be changed afterwards. Otherwise go on with the likeliest choice, and say what you chose. This holds also where a skill says to ask first. After you hand over, say what the person should ask you once they are done. That request can go on in the tab you kept, with chrome_continue_tab. Take nothing for done until you have looked.
- In a turn that uses Chrome or a skill, keep the final answer under 3000 characters.
Skills:"#;

pub struct Skills {
    store: MemStore,
    offered: Vec<String>,
    reads: usize,
}
impl Skills {
    /// The library, limited to the skills whose required operations the app offers.
    pub fn offered<'a>(capabilities: impl Iterator<Item = &'a str>) -> Self {
        let offered: Vec<String> = capabilities.map(str::to_owned).collect();
        let mut store = MemStore::new();
        // Without a browser tool no skill applies, so most turns skip the import.
        if offered.iter().any(|cap| cap.starts_with("browser.")) {
            // The tests import the same pack, so this can't fail in a build that passed.
            let mut pack: Value = serde_json::from_str(PACK).unwrap_or_default();
            let records: Vec<SkillRecord> =
                serde_json::from_value(pack["records"].take()).unwrap_or_default();
            let _ = SkillsEngine::new().import_pack(&mut store, "chromelet-browser", records);
        }
        Self {
            store,
            offered,
            reads: 0,
        }
    }
    /// Skills that share words with the query, best first.
    fn matching(&mut self, query: &str, limit: u8) -> Vec<(String, String)> {
        // The library answers an empty query with everything it has.
        if !query.contains(char::is_alphanumeric) {
            return Vec::new();
        }
        self.search(query, limit)
    }
    fn search(&mut self, query: &str, limit: u8) -> Vec<(String, String)> {
        let request = SearchRequest {
            query: query.into(),
            limit,
            advertised_ops: self.offered.clone(),
            ..Default::default()
        };
        let found = SkillsEngine::new().search(&mut self.store, &request);
        found.map_or_else(
            |_| Vec::new(),
            |(hits, _)| {
                hits.into_iter()
                    .map(|hit| (hit.entry.canonical_path, hit.entry.description))
                    .collect()
            },
        )
    }
    /// The record at `path`, if the app offers what it needs.
    fn record(&mut self, path: &str) -> Option<SkillRecord> {
        let (reply, _) = SkillsEngine::new().read(&mut self.store, path).ok()?;
        let needs = &reply.record.scope.required_capabilities;
        needs
            .iter()
            .all(|need| self.offered.contains(need))
            .then_some(reply.record)
    }
    pub fn is_empty(&mut self) -> bool {
        self.search("", 1).is_empty()
    }
    pub fn is_tool(name: &str) -> bool {
        name == TOOL || name == FIND
    }
    pub fn tools() -> [Value; 2] {
        let tool = |name: &str, description: &str, argument: &str| {
            json!({"type":"function","function":{
                "name": name,
                "description": description,
                "parameters": {"type":"object","properties":{argument:{"type":"string"}},"required":[argument],"additionalProperties":false},
            }})
        };
        [
            tool(
                TOOL,
                "Read one skill in full, by its path, such as browser/read-page.",
                "path",
            ),
            tool(
                FIND,
                "Search the skill library for other skills, with a few English words for what you want to do. Gives paths and descriptions.",
                "query",
            ),
        ]
    }
    /// The skills that fit the request best, then those that help with most tasks.
    pub fn list(&mut self, request: &str) -> Vec<(String, String)> {
        let mut list = self.matching(request, MATCHED);
        for path in GENERAL {
            if list.iter().all(|(listed, _)| listed != path)
                && let Some(record) = self.record(path)
            {
                list.push((path.into(), record.description));
            }
        }
        list
    }
    /// The part of the prompt about skills. A request of a few words, such as "yes, do
    /// it", is looked up together with what the person said before it.
    pub fn index(&mut self, request: &str, before: Option<&str>) -> String {
        let short = request.split_whitespace().nth(SHORT).is_none();
        let request = match before.filter(|_| short) {
            Some(before) => format!("{before} {request}"),
            None => request.to_owned(),
        };
        let list = self.list(&request);
        let ready = list.first().and_then(|(path, _)| {
            matches!(
                path.as_str(),
                "browser/edit-page" | "browser/clear-page" | "browser/annotate-page"
            )
            .then(|| self.record(path))
            .flatten()
        });
        let mut index = list
            .iter()
            .fold(INTRO.to_owned(), |index, (path, description)| {
                index + format!("\n  {path}: {description}").as_str()
            });
        if let Some(record) = ready {
            index += &format!(
                "\n\nSkill supplied for this request (no read_skill needed): {}\n{}",
                record.path,
                record.inline_payload.as_deref().unwrap_or("")
            );
        }
        index
    }
    pub fn used(&self) -> bool {
        self.reads > 0
    }
    /// Whether another read or search is still free of the turn's round and call limits.
    pub fn can_read(&self) -> bool {
        self.reads < READS
    }
    pub fn answer(&mut self, tool: &str, args: &Value) -> Value {
        if !self.can_read() {
            return json!({"error":"skill_limit_reached","note":"Continue with what you have read."});
        }
        self.reads += 1;
        if tool == FIND {
            let found = self.matching(args["query"].as_str().unwrap_or(""), FOUND);
            if found.is_empty() {
                return json!({"error":"not_found","note":"No skill has these words. Try others, in English, or go on without one."});
            }
            let found = found.iter();
            return json!({"skills": found.map(|(path, about)| json!({"path":path,"description":about})).collect::<Vec<_>>()});
        }
        let path = args["path"].as_str().unwrap_or("");
        let found = self.record(path);
        match found.or_else(|| self.record(&format!("browser/{path}"))) {
            Some(record) => json!({"path": record.path, "skill": record.inline_payload}),
            None => {
                json!({"error":"not_found","note":"Use a path from the list of skills or from find_skill."})
            }
        }
    }
}

/// Only lookup metadata goes into turn logs, never the guidance text.
pub fn trace_result(tool: &str, args: &Value, result: &Value) -> Value {
    json!({"path":args.get("path"),"query":args.get("query"),
        "found": if tool == FIND { result["skills"].as_array().is_some_and(|hits| !hits.is_empty()) } else { result.get("skill").is_some() },
        "error":result.get("error")})
}
