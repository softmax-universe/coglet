//! Pure, deterministic Sleep admission and exact-text consolidation.
//!
//! No I/O, policy installer, scheduler or authority API. The trusted caller must
//! supply an immutable Cut and the **entire target's historical dependency set**
//! before making bytes readable (ADR-0048). These labels are not authorization.
//! Every derived record, ask and account inherits that full union, even when text
//! is omitted. The caller must retain independent sole-Store custody and freshly
//! authorize the full union before publication, including provider dispatch.
use serde::Serialize;
use std::collections::BTreeSet;
use std::io::{self, Write};

pub const MAX_KEPT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ACCOUNT_CHARS: usize = 12_000;
pub const MIN_STEPS_BETWEEN: u64 = 200;
pub const MAX_STEPS_BETWEEN: u64 = 20_000;
pub const MAX_ASKS: usize = 3;
pub const MAX_ASK_CHARS: usize = 600;
pub const MAX_CUT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 2048;
pub const MAX_ENTRY_BYTES: usize = 64 * 1024;
pub const MAX_DEPENDENCIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    UnknownProvenance,
    Invalid,
    NotDue,
    ClockRegressed,
}

/// Source binding, NOT a permission. Different generations remain distinct.
/// Private fields and no Deserialize prevent bypassing validation on this API.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Dependency {
    source_id: String,
    source_generation: u64,
    owner_principal: String,
    scope: String,
}
impl Dependency {
    pub fn new(
        source_id: impl Into<String>,
        source_generation: u64,
        owner_principal: impl Into<String>,
        scope: impl Into<String>,
    ) -> Result<Self, Error> {
        let result = Self {
            source_id: source_id.into(),
            source_generation,
            owner_principal: owner_principal.into(),
            scope: scope.into(),
        };
        if source_generation == 0
            || [&result.source_id, &result.owner_principal, &result.scope]
                .iter()
                .any(|s| s.is_empty() || s.len() > 128)
        {
            return Err(Error::UnknownProvenance);
        }
        Ok(result)
    }
    pub fn source_id(&self) -> &str {
        &self.source_id
    }
    pub fn source_generation(&self) -> u64 {
        self.source_generation
    }
    pub fn owner_principal(&self) -> &str {
        &self.owner_principal
    }
    pub fn scope(&self) -> &str {
        &self.scope
    }
}

pub(crate) fn union(deps: impl IntoIterator<Item = Dependency>) -> Result<Vec<Dependency>, Error> {
    let mut set = BTreeSet::new();
    for dep in deps {
        set.insert(dep);
        if set.len() > MAX_DEPENDENCIES {
            return Err(Error::Limit("dependencies"));
        }
    }
    Ok(set.into_iter().collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    text: String,
    dependencies: Vec<Dependency>,
}
impl Entry {
    pub fn new(text: impl Into<String>, dependencies: Vec<Dependency>) -> Result<Self, Error> {
        let text = text.into();
        if text.is_empty() {
            return Err(Error::Invalid);
        }
        if text.len() > MAX_ENTRY_BYTES {
            return Err(Error::Limit("entry bytes"));
        }
        let dependencies = union(dependencies)?;
        if dependencies.is_empty() {
            return Err(Error::UnknownProvenance);
        }
        Ok(Self { text, dependencies })
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn dependencies(&self) -> &[Dependency] {
        &self.dependencies
    }
}

/// Owned snapshot, ordered oldest first. Caller pins trace/corpus identity and
/// trusted target-wide custody externally; per-entry labels cannot replace it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cut {
    step: u64,
    dependencies: Vec<Dependency>,
    entries: Vec<Entry>,
}
impl Cut {
    pub fn new(
        step: u64,
        dependencies: Vec<Dependency>,
        entries: Vec<Entry>,
    ) -> Result<Self, Error> {
        if entries.len() > MAX_ENTRIES {
            return Err(Error::Limit("entries"));
        }
        let dependencies = union(dependencies)?;
        for entry in &entries {
            if entry
                .dependencies
                .iter()
                .any(|d| dependencies.binary_search(d).is_err())
            {
                return Err(Error::UnknownProvenance);
            }
        }
        let cut = Self {
            step,
            dependencies,
            entries,
        };
        serialized_bytes(&cut, MAX_CUT_BYTES)?;
        Ok(cut)
    }
    pub fn step(&self) -> u64 {
        self.step
    }
}

/// Adapter maps these requests to Asker::Sleep, Deferred urgency. No request
/// installs policy, implies spend approval, or authorizes a provider disclosure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AskKind {
    ReviewMemory,
    ReviewPolicy,
    LookWider,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ask {
    kind: AskKind,
    about: String,
    brief: String,
}
impl Ask {
    pub fn new(
        kind: AskKind,
        about: impl Into<String>,
        brief: impl Into<String>,
    ) -> Result<Self, Error> {
        let about = about.into();
        let brief = brief.into();
        if about.is_empty() || about.len() > 128 || brief.is_empty() {
            return Err(Error::Invalid);
        }
        if brief.chars().count() > MAX_ASK_CHARS {
            return Err(Error::Limit("ask chars"));
        }
        Ok(Self { kind, about, brief })
    }
    pub fn kind(&self) -> AskKind {
        self.kind
    }
    pub fn about(&self) -> &str {
        &self.about
    }
    pub fn brief(&self) -> &str {
        &self.brief
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopedAsk {
    request: Ask,
    dependencies: Vec<Dependency>,
}
impl ScopedAsk {
    pub fn request(&self) -> &Ask {
        &self.request
    }
    pub fn dependencies(&self) -> &[Dependency] {
        &self.dependencies
    }
}

/// Entire serialized account (metadata/escaping/asks included) is <=12,000
/// Unicode scalar values. Dropping text never drops the dependency union.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    step: u64,
    dependencies: Vec<Dependency>,
    records: Vec<Entry>,
    asks: Vec<ScopedAsk>,
}
impl Account {
    pub fn records(&self) -> &[Entry] {
        &self.records
    }
    pub fn asks(&self) -> &[ScopedAsk] {
        &self.asks
    }
    pub fn dependencies(&self) -> &[Dependency] {
        &self.dependencies
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Output {
    kept: Vec<Entry>,
    account: Account,
}
impl Output {
    pub fn kept(&self) -> &[Entry] {
        &self.kept
    }
    pub fn account(&self) -> &Account {
        &self.account
    }
}

/// Host persists successful checkpoints with its own output transaction. This
/// in-memory helper has no restore/export authority or automatic background task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sleep {
    last_step: u64,
    dependencies: Vec<Dependency>,
}
impl Sleep {
    /// Baseline committed step (zero for a new target). On restart the embedding
    /// runner must restore historical custody; do not infer it from kept text.
    pub fn new(baseline_step: u64) -> Self {
        Self {
            last_step: baseline_step,
            dependencies: Vec::new(),
        }
    }
    pub fn last_step(&self) -> u64 {
        self.last_step
    }
    /// Suggested schedule is clamped by hard spacing. At MAX steps it is due
    /// regardless of the suggestion; callers still own invocation/liveness.
    pub fn due(&self, step: u64, requested: bool) -> Result<bool, Error> {
        let elapsed = step
            .checked_sub(self.last_step)
            .ok_or(Error::ClockRegressed)?;
        Ok(elapsed >= MAX_STEPS_BETWEEN || (elapsed >= MIN_STEPS_BETWEEN && requested))
    }
    /// Consolidate equal text, newest first; drop oldest/oversized-to-fit records.
    /// This is extractive consolidation, not a model-generated semantic summary.
    /// All checks precede checkpoint publication; failure leaves self unchanged.
    pub fn run(&mut self, cut: &Cut, requested: bool, asks: &[Ask]) -> Result<Output, Error> {
        if !self.due(cut.step, requested)? {
            return Err(Error::NotDue);
        }
        if asks.len() > MAX_ASKS {
            return Err(Error::Limit("asks"));
        }
        let dependencies = union(self.dependencies.iter().chain(&cut.dependencies).cloned())?;
        let mut account = Account {
            step: cut.step,
            dependencies: dependencies.clone(),
            records: vec![],
            asks: asks
                .iter()
                .map(|request| ScopedAsk {
                    request: request.clone(),
                    dependencies: dependencies.clone(),
                })
                .collect(),
        };
        let mut chars = serde_json::to_string(&account)
            .map_err(|_| Error::Invalid)?
            .chars()
            .count();
        if chars > MAX_ACCOUNT_CHARS {
            return Err(Error::Limit("account chars"));
        }
        let mut kept = Vec::new();
        let mut bytes = 2; // JSON array brackets, plus record commas below.
        let mut seen = BTreeSet::new();
        for entry in cut.entries.iter().rev() {
            if !seen.insert(&entry.text) {
                continue;
            }
            let record = Entry {
                text: entry.text.clone(),
                dependencies: dependencies.clone(),
            };
            let encoded = serde_json::to_string(&record).map_err(|_| Error::Invalid)?;
            let added_bytes = encoded.len() + usize::from(!kept.is_empty());
            if added_bytes > MAX_KEPT_BYTES - bytes {
                continue;
            }
            bytes += added_bytes;
            let added_chars = encoded.chars().count() + usize::from(!account.records.is_empty());
            if added_chars <= MAX_ACCOUNT_CHARS - chars {
                chars += added_chars;
                account.records.push(record.clone());
            }
            kept.push(record);
        }
        self.dependencies = dependencies;
        self.last_step = cut.step;
        Ok(Output { kept, account })
    }
}

/// Count serialization without allocating an unbounded encoded snapshot.
fn serialized_bytes(value: &impl Serialize, max: usize) -> Result<usize, Error> {
    struct Counter {
        used: usize,
        max: usize,
    }
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.max - self.used {
                return Err(io::Error::other("byte limit"));
            }
            self.used += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter { used: 0, max };
    serde_json::to_writer(&mut counter, value).map_err(|_| Error::Limit("snapshot bytes"))?;
    Ok(counter.used)
}
