//! Offline SFMD-style presentation spike, not an SFMD parser or new wire API.
//!
//! Trusted, release-pinned data defines views and exact operation/schema bindings.
//! Markdown is presentation only: it cannot grant authority, fetch a URL, inject a
//! secret, or execute shell. The embedding adapter remains final authority and must
//! serialize grant replacement with dispatch. No live adapter is installed here.
use coglet_types::{Act, Capabilities, Grants, Read};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub type Result<T> = std::result::Result<T, String>;
pub const MAX_CATALOG_BYTES: usize = 64 * 1024;
pub const MAX_VIEW_BYTES: usize = 4096;
pub const MAX_OPERATIONS: usize = 128;

/// Exact bytes of a locally supplied schema; URIs are never dereferenced.
pub fn schema_pin(schema: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(schema))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Act,
}

#[derive(Clone, Debug)]
pub struct Operation {
    pub name: String,
    pub kind: Kind,
    /// Short presentation label, never used for dispatch.
    pub label: String,
    pub schema: Vec<u8>,
    /// Facts produced by earlier successful actions in this session.
    pub requires: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub struct View {
    pub name: String,
    pub requires: BTreeSet<String>,
    pub operations: Vec<Operation>,
}

/// Minimal binding seam using the existing generated protocol envelopes. This
/// trait deliberately has no shell, URL-fetch, credential or ambient-OS method.
/// Implementations validate args against their trusted schema and durably record
/// accept/outcome before acknowledging; Err must not unlock downstream views.
pub trait AdapterApi {
    fn observe(&mut self, read: &Read) -> Result<Vec<u8>>;
    fn act(&mut self, act: &Act) -> Result<Vec<u8>>;
}

pub struct Bridge {
    views: Vec<View>,
    facts: BTreeMap<String, BTreeSet<String>>,
    /// Pin of the complete ordered declarative document, including preconditions.
    document_pin: String,
}

fn atom(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn shell(name: &str) -> bool {
    name.split('.')
        .any(|s| matches!(s, "shell" | "exec" | "terminal" | "spawn"))
}

impl Bridge {
    pub fn new(views: Vec<View>, expected_document_pin: &str) -> Result<Self> {
        let bytes = Self::document(&views)?;
        let document_pin = schema_pin(&bytes);
        if document_pin != expected_document_pin {
            return Err("document pin mismatch".into());
        }
        Ok(Self {
            views,
            facts: BTreeMap::new(),
            document_pin,
        })
    }

    /// Canonical, length-delimited document bytes (not a human Markdown parser).
    /// Sorting fact sets and retaining declared view/operation order makes replay
    /// independent of hash iteration, clocks and host environment.
    pub fn document(views: &[View]) -> Result<Vec<u8>> {
        // Check the complete encoded addition before writing even its prefix.
        // All catalog writes share this cumulative budget, including fact sets.
        fn budget(out: &[u8], extra: usize) -> Result<()> {
            if extra > MAX_CATALOG_BYTES.saturating_sub(out.len()) {
                return Err("catalog byte budget".into());
            }
            Ok(())
        }
        fn count(out: &mut Vec<u8>, value: usize) -> Result<()> {
            budget(out, 8)?;
            out.extend_from_slice(&(value as u64).to_be_bytes());
            Ok(())
        }
        fn field(out: &mut Vec<u8>, value: &[u8]) -> Result<()> {
            let encoded_len = value.len().checked_add(8).ok_or("catalog byte budget")?;
            budget(out, encoded_len)?;
            out.extend_from_slice(&(value.len() as u64).to_be_bytes());
            out.extend_from_slice(value);
            Ok(())
        }
        fn facts(out: &mut Vec<u8>, values: &BTreeSet<String>) -> Result<()> {
            count(out, values.len())?;
            for value in values {
                if !atom(value) {
                    return Err("invalid prerequisite".into());
                }
                field(out, value.as_bytes())?;
            }
            Ok(())
        }
        if views.is_empty() || views.len() > MAX_OPERATIONS {
            return Err("view budget".into());
        }
        let mut out = b"sfmd-prototype-v1".to_vec();
        let mut names = BTreeSet::new();
        let mut operations = BTreeSet::new();
        for view in views {
            if !atom(&view.name) || !names.insert(&view.name) {
                return Err("invalid view".into());
            }
            field(&mut out, view.name.as_bytes())?;
            facts(&mut out, &view.requires)?;
            count(&mut out, view.operations.len())?;
            for op in &view.operations {
                if !atom(&op.name)
                    || shell(&op.name)
                    || !operations.insert(&op.name)
                    || operations.len() > MAX_OPERATIONS
                    || op.schema.len() > MAX_VIEW_BYTES
                    || op.label.len() > 160
                    || op.label.contains(['\n', '\r'])
                {
                    return Err("invalid operation or budget".into());
                }
                field(&mut out, op.name.as_bytes())?;
                field(
                    &mut out,
                    if op.kind == Kind::Read {
                        b"read"
                    } else {
                        b"act"
                    },
                )?;
                field(&mut out, op.label.as_bytes())?;
                field(&mut out, &op.schema)?;
                facts(&mut out, &op.requires)?;
            }
        }
        Ok(out)
    }

    pub fn document_pin(&self) -> &str {
        &self.document_pin
    }

    /// Constant resident interface: independent of number of tools/views. The
    /// document pin is held by the host, not repeated in every LLM prompt.
    pub fn root(&self) -> &'static str {
        "# App\n/open index:N: discover a bounded page of available views.\n/open view: read a staged Markdown view.\n/act operation: submit a typed action.\nOnly current affordances are available; presentation never grants authority.\n"
    }

    /// Local projection of pinned catalog metadata, not adapter state. Paginated
    /// by declared view position so the resident prompt never grows with catalog.
    #[allow(clippy::too_many_arguments)]
    pub fn index(
        &self,
        page: usize,
        caps: &Capabilities,
        grants: &Grants,
        coglet: &str,
        epoch: u64,
        now: u64,
    ) -> Result<String> {
        let start = page.checked_mul(8).ok_or("page overflow")?;
        if start >= self.views.len() {
            return Err("unknown index page".into());
        }
        let mut text = String::from("# Views\n");
        for view in self.views.iter().skip(start).take(8) {
            if let Some(op) = view.operations.iter().find(|op| {
                op.kind == Kind::Read
                    && self.ready(view, op, coglet)
                    && self.authorize(caps, grants, coglet, epoch, now, op).is_ok()
            }) {
                text.push_str(&format!("- /open {} via {}\n", view.name, op.name));
            }
        }
        if start + 8 < self.views.len() {
            text.push_str(&format!("- /open index:{}\n", page + 1));
        }
        if text.len() > MAX_VIEW_BYTES {
            return Err("index byte budget".into());
        }
        Ok(text)
    }

    fn ready(&self, view: &View, op: &Operation, coglet: &str) -> bool {
        let empty = BTreeSet::new();
        let facts = self.facts.get(coglet).unwrap_or(&empty);
        view.requires.is_subset(facts) && op.requires.is_subset(facts)
    }

    /// Flat control: identical ordering/text/schema pins, without causal hiding.
    /// This is a measurement control, never an alternate admission path.
    pub fn flat(&self) -> Result<String> {
        let mut text = String::new();
        for view in &self.views {
            text.push_str(&format!("# {}\n", view.name));
            for op in &view.operations {
                text.push_str(&Self::line(op));
            }
        }
        if text.len() > MAX_CATALOG_BYTES {
            return Err("catalog rendering budget".into());
        }
        Ok(text)
    }

    fn line(op: &Operation) -> String {
        format!(
            "- /{} {}: {} [{}]\n",
            if op.kind == Kind::Read { "open" } else { "act" },
            op.name,
            op.label,
            schema_pin(&op.schema)
        )
    }

    fn operation(&self, name: &str, kind: Kind) -> Result<(&View, &Operation)> {
        self.views
            .iter()
            .find_map(|v| {
                v.operations
                    .iter()
                    .find(|o| o.name == name && o.kind == kind)
                    .map(|o| (v, o))
            })
            .ok_or_else(|| "unknown operation/direction".into())
    }

    /// Check the *current* snapshots, not prompt-time authority. Exclusive
    /// resources must be held in the same grant entry as the operation.
    #[allow(clippy::too_many_arguments)]
    fn authorize(
        &self,
        caps: &Capabilities,
        grants: &Grants,
        coglet: &str,
        epoch: u64,
        now: u64,
        op: &Operation,
    ) -> Result<()> {
        caps.to_cbor()?;
        grants.to_cbor()?;
        if epoch != grants.epoch || epoch == 0 || caps.revision == 0 || shell(&op.name) {
            return Err("permission_denied".into());
        }
        let entries: Vec<_> = caps
            .entries
            .iter()
            .filter(|e| {
                e.reads.contains(&op.name)
                    || e.actions.contains(&op.name)
                    || e.events.contains(&op.name)
            })
            .collect();
        if entries.len() != 1 {
            return Err("ambiguous/missing capability".into());
        }
        let entry = entries[0];
        let direction = if op.kind == Kind::Read {
            &entry.reads
        } else {
            &entry.actions
        };
        let pin = coglet_types::Value::Text(schema_pin(&op.schema));
        if !direction.contains(&op.name) || entry.schemas.get(&op.name) != Some(&pin) {
            return Err("capability pin/direction mismatch".into());
        }
        if !grants.entries.iter().any(|g| {
            g.coglet == coglet
                && now < g.expires
                && g.operations.contains(&op.name)
                && entry.exclusive.iter().all(|r| g.resources.contains(r))
        }) {
            return Err("permission_denied".into());
        }
        for resource in &entry.exclusive {
            if grants
                .entries
                .iter()
                .filter(|g| now < g.expires && g.resources.contains(resource))
                .count()
                != 1
            {
                return Err("ambiguous resource owner".into());
            }
        }
        Ok(())
    }

    /// `/open`: invoke only an admitted existing Read, then render the named view.
    /// Caller supplies host-authenticated coglet identity and monotonic time.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &self,
        view_name: &str,
        read: &Read,
        caps: &Capabilities,
        grants: &Grants,
        bound_coglet: &str,
        now: u64,
        api: &mut impl AdapterApi,
    ) -> Result<(String, Vec<u8>)> {
        read.to_cbor()?;
        let (view, op) = self.operation(&read.capability, Kind::Read)?;
        if view.name != view_name
            || read.coglet != bound_coglet
            || now >= read.deadline
            || !self.ready(view, op, bound_coglet)
        {
            return Err("view/identity/deadline/precondition".into());
        }
        self.authorize(caps, grants, bound_coglet, read.grant_epoch, now, op)?;
        let text = self.render(view, caps, grants, bound_coglet, read.grant_epoch, now)?;
        let snapshot = api.observe(read)?;
        if snapshot.len() > MAX_VIEW_BYTES {
            return Err("snapshot byte budget".into());
        }
        Ok((text, snapshot))
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        view: &View,
        caps: &Capabilities,
        grants: &Grants,
        coglet: &str,
        epoch: u64,
        now: u64,
    ) -> Result<String> {
        let mut text = format!("# {}\n", view.name);
        for op in &view.operations {
            let completed = op.kind == Kind::Act
                && self.facts.get(coglet).is_some_and(|f| f.contains(&op.name));
            if !completed
                && self.ready(view, op, coglet)
                && self.authorize(caps, grants, coglet, epoch, now, op).is_ok()
            {
                text.push_str(&Self::line(op));
            }
        }
        if text.len() > MAX_VIEW_BYTES {
            return Err("view byte budget".into());
        }
        Ok(text)
    }

    /// `/act`: exact generated Act goes to the adapter unchanged. Successful
    /// terminal response unlocks that operation's fact; rejection unlocks nothing.
    /// This synchronous spike has no retries or physical effects of its own.
    #[allow(clippy::too_many_arguments)]
    pub fn act(
        &mut self,
        act: &Act,
        caps: &Capabilities,
        grants: &Grants,
        bound_coglet: &str,
        now: u64,
        api: &mut impl AdapterApi,
    ) -> Result<Vec<u8>> {
        act.to_cbor()?;
        let (view, op) = self.operation(&act.action.capability, Kind::Act)?;
        if act.action.coglet != bound_coglet
            || now >= act.action.deadline
            || !self.ready(view, op, bound_coglet)
        {
            return Err("identity/deadline/precondition".into());
        }
        self.authorize(caps, grants, bound_coglet, act.grant_epoch, now, op)?;
        let outcome = api.act(act)?;
        if outcome.len() > MAX_VIEW_BYTES {
            return Err("outcome byte budget".into());
        }
        // Require a typed action.outcome, not arbitrary bytes or an admission ACK.
        let value: serde_json::Value = coglet_types::decode_typed("action-outcome", &outcome)?;
        if value["id"] != act.action.id || value["correlation_id"] != act.action.correlation_id {
            return Err("outcome binding mismatch".into());
        }
        if value["status"] == "succeeded" {
            self.facts
                .entry(bound_coglet.to_owned())
                .or_default()
                .insert(act.action.capability.clone());
        }
        Ok(outcome)
    }
}

/// Reproducible UTF-8 byte/4 proxy, rounded up per message. Not a model tokenizer
/// or the paper's token counts; compare only within this fixture/encoding.
pub fn estimated_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub resident_tokens: usize,
    pub episode_tokens: usize,
    pub wrong_actions: usize,
    pub attempts: usize,
}
impl Metrics {
    pub fn new(resident: &str) -> Self {
        Self {
            resident_tokens: estimated_tokens(resident),
            ..Self::default()
        }
    }
    /// Account for every injected prompt, selected request and returned response,
    /// including wrong attempts; correctness comes from the fixture's oracle.
    pub fn turn(&mut self, prompt: &str, request: &str, response: &str, correct: bool) {
        self.episode_tokens +=
            estimated_tokens(prompt) + estimated_tokens(request) + estimated_tokens(response);
        self.attempts += 1;
        self.wrong_actions += usize::from(!correct);
    }
    pub fn wrong_action_rate(&self) -> f64 {
        if self.attempts == 0 {
            0.0
        } else {
            self.wrong_actions as f64 / self.attempts as f64
        }
    }
}

/// Helper for trusted fixture/build code; does not authorize any operation.
pub fn requirements(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| (*s).to_owned()).collect()
}

/// Schema map helper avoids any remote resolver in this prototype.
pub fn pins(operations: &[Operation]) -> BTreeMap<String, coglet_types::Value> {
    operations
        .iter()
        .map(|o| {
            (
                o.name.clone(),
                coglet_types::Value::Text(schema_pin(&o.schema)),
            )
        })
        .collect()
}
