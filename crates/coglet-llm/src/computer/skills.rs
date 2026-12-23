//! Written guidance for Chrome tasks. The prompt lists every skill; the model
//! reads one in full with `read_skill`, which is answered here and never
//! reaches the app. Skills are text: they hold no code and grant nothing.
//!
//! `browser.pack.json` is a generated copy. Edit the skills in
//! softmax-universe/chromelet (`skills/browser/`), then copy its built pack
//! here. Current copy: chromelet 59fbd03ee9ebd49fd8c9da74cf3134b81b8fb0da.
use serde_json::{Value, json};

pub const PACK: &str = include_str!("browser.pack.json");
pub const TOOL: &str = "read_skill";
/// Reads allowed in a turn. They have their own limit, so reading one does not
/// use up the few rounds a turn has before it opens Chrome.
pub const READS: usize = 6;

const INTRO: &str = r#"
- Skills are tested ways to do common browser tasks. Before a task that one of them covers, or when a step fails, read it with read_skill, then follow it. Skills name the tools without chrome_, so act means chrome_act. There is no commit tool here: leave that step to the person, as above.
- If a skill and a tool result's note disagree, follow the note. cancelled means all browsing is over for this turn; tab_lost means only that tab is.
- This turn ends with your answer, so if a detail is missing, ask before you open anything. After you hand over, say what the person should ask you once they are done. That request can go on in the tab you kept, with chrome_continue_tab. Take nothing for done until you have looked.
- In a turn that uses Chrome or a skill, keep the final answer under 3000 characters.
Skills:"#;

pub struct Skills {
    records: Vec<Value>,
    reads: usize,
}
impl Skills {
    /// The skills whose required operations the app offers in this turn.
    pub fn offered<'a>(capabilities: impl Iterator<Item = &'a str>) -> Self {
        let offered: Vec<&str> = capabilities.collect();
        let mut pack: Value = serde_json::from_str(PACK).unwrap_or_default();
        let mut records = match pack["records"].take() {
            Value::Array(records) => records,
            _ => Vec::new(),
        };
        records.retain(|record| {
            record["scope"]["required_capabilities"]
                .as_array()
                .is_some_and(|needs| {
                    !needs.is_empty()
                        && needs
                            .iter()
                            .all(|need| need.as_str().is_some_and(|need| offered.contains(&need)))
                })
        });
        Self { records, reads: 0 }
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn tool(&self) -> Value {
        let paths: Vec<&Value> = self.records.iter().map(|record| &record["path"]).collect();
        json!({"type":"function","function":{
            "name": TOOL,
            "description": "Read one skill from the list in full.",
            "parameters": {"type":"object","properties":{"path":{"type":"string","enum":paths}},"required":["path"],"additionalProperties":false},
        }})
    }
    pub fn index(&self) -> String {
        self.records.iter().fold(INTRO.to_owned(), |index, record| {
            let text = |key: &str| record[key].as_str().unwrap_or("").to_owned();
            index + format!("\n  {}: {}", text("path"), text("description")).as_str()
        })
    }
    pub fn used(&self) -> bool {
        self.reads > 0
    }
    /// Whether another read is still free of the turn's round and call limits.
    pub fn can_read(&self) -> bool {
        self.reads < READS
    }
    pub fn read(&mut self, args: &Value) -> Value {
        if !self.can_read() {
            return json!({"error":"skill_limit_reached","note":"Continue with what you have read."});
        }
        self.reads += 1;
        match self
            .records
            .iter()
            .find(|record| record["path"] == args["path"])
        {
            Some(record) => json!({"path": record["path"], "skill": record["inline_payload"]}),
            None => json!({"error":"not_found","note":"Use a path from the list of skills."}),
        }
    }
}
