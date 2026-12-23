//! What a coglet shows of itself: numbers, facts and tables, in the order it
//! wants them. A host such as Cogora returns them with the coglet and draws them
//! in its console.
//!
//! A panel is data in [`PANEL_PATH`], written in the same commit as the state it
//! was made from. Whoever may read the coglet may read its panel, also those who
//! may not read its state: leave out what is private. A host may cut long texts
//! and lists, and draws no markup and no links from a panel.
use serde::Serialize;
use serde_json::Value;

pub const PANEL_PATH: &str = "/data/panel.json";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Panel {
    version: u32,
    sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Section {
    Metrics {
        title: String,
        items: Vec<Metric>,
    },
    Kv {
        title: String,
        items: Vec<(String, Value)>,
    },
    Pills {
        title: String,
        items: Vec<Value>,
    },
    Table {
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
    },
}

/// How a number is to be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Warn,
    Bad,
}

/// One number, or a word such as the phase of a job.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Metric {
    /// Stays the same when the label changes, for programs that read it.
    name: String,
    value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<Level>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    trend: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

impl Metric {
    pub fn new(name: &str, value: impl Into<Value>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            label: None,
            unit: None,
            max: None,
            level: None,
            trend: Vec::new(),
            note: None,
        }
    }
    /// What people read instead of the name.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// `ms`, `%` and `B` (bytes) are written the way people expect them; any
    /// other unit follows the number.
    pub fn unit(mut self, unit: &str) -> Self {
        self.unit = Some(unit.into());
        self
    }
    /// The most it can be, drawn as a bar.
    pub fn max(mut self, max: f64) -> Self {
        self.max = Some(max);
        self
    }
    pub fn level(mut self, level: Level) -> Self {
        self.level = Some(level);
        self
    }
    /// Earlier values, oldest first. The coglet keeps them itself.
    pub fn trend(mut self, values: impl IntoIterator<Item = f64>) -> Self {
        self.trend = values.into_iter().collect();
        self
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel {
    pub fn new() -> Self {
        Self {
            version: 1,
            sections: Vec::new(),
        }
    }
    pub fn metrics(self, title: &str, items: impl IntoIterator<Item = Metric>) -> Self {
        self.with(Section::Metrics {
            title: title.into(),
            items: items.into_iter().collect(),
        })
    }
    /// Names and what belongs to them.
    pub fn facts<K: Into<String>, V: Into<Value>>(
        self,
        title: &str,
        items: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        let items = items.into_iter().map(|(k, v)| (k.into(), v.into()));
        self.with(Section::Kv {
            title: title.into(),
            items: items.collect(),
        })
    }
    /// A few short words.
    pub fn pills<V: Into<Value>>(self, title: &str, items: impl IntoIterator<Item = V>) -> Self {
        self.with(Section::Pills {
            title: title.into(),
            items: items.into_iter().map(Into::into).collect(),
        })
    }
    pub fn table(
        self,
        title: &str,
        columns: &[&str],
        rows: impl IntoIterator<Item = Vec<Value>>,
    ) -> Self {
        self.with(Section::Table {
            title: title.into(),
            columns: columns.iter().map(|c| (*c).into()).collect(),
            rows: rows.into_iter().collect(),
        })
    }
    fn with(mut self, section: Section) -> Self {
        self.sections.push(section);
        self
    }
}
