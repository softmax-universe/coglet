//! Generic shadow-turn coglet: router-fed transcript turn -> memory query -> one
//! `llm.complete` -> reply plan kept as shadow data. No action is ever emitted.
//!
//! * The turn arrives as an authenticated inbox message (`observation_kind`, default
//!   `babybear.transcript_turn` from the pinned product catalog) whose sender equals the
//!   pinned router; any other sender never ticks the loop.
//! * Every deployment input is read from the signed code bundle: `/code/config.json`
//!   (identities, route, permitted devices) and `/code/memory/seed.jsonl` (the pinned
//!   memory corpus). Nothing is read from the network, clock or a home store.
//! * Fail closed: a turn whose speaker/device binding is inconsistent, whose device is
//!   not permitted, or whose text is empty is counted as a bad observation and costs no
//!   provider call.
//! * The reply (`text` plus an `expression` hint) lands in the loop's own state file
//!   `/data/fast-loop.json` as `plan`. It is data for shadow comparison only.
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted, FastLoop};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_memory::{Record, query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The product event kind the pinned Baby Bear transcript catalog defines.
pub const TURN_KIND: &str = "babybear.transcript_turn";
const CONFIG_PATH: &str = "/code/config.json";
const MEMORY_PATH: &str = "/code/memory/seed.jsonl";
const MAX_REPLY_BYTES: usize = 1024;
/// Closed expression vocabulary for the shadow hint.
pub const EXPRESSIONS: [&str; 5] = ["neutral", "happy", "curious", "sorry", "thinking"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestConfig {
    pub coglet: String,
    /// The pinned router's hub identity: sole accepted sender of turns and replies.
    pub router: String,
    pub route: String,
    pub permitted_devices: Vec<String>,
    #[serde(default = "default_hits")]
    pub memory_hits: usize,
}
fn default_hits() -> usize {
    3
}

/// Shadow reply data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub text: String,
    pub expression: String,
}

#[derive(Debug, Clone)]
pub struct Turn {
    pub text: String,
}

pub struct Shadow {
    permitted_devices: Vec<String>,
    memory: Vec<Record>,
    hits: usize,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.is_empty())
}

impl Controller for Shadow {
    type Plan = Reply;
    type Obs = Turn;

    fn observation_kind(&self) -> &str {
        TURN_KIND
    }

    /// Closed `turn` shape of the pinned catalog, plus the binding checks that make an
    /// unknown speaker or device fail closed.
    fn parse_observation(&self, payload: &Value) -> Option<Turn> {
        let object = payload.as_object()?;
        let utterance = text(payload, "utterance")?;
        let device = text(payload, "device_id")?;
        let speaker = payload.get("speaker")?;
        let heard = payload.get("heard_user")?;
        text(payload, "client_turn_id")?;
        if utterance.len() != 32 || !utterance.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        if !object.contains_key("heard_reply") || !object.contains_key("timing") {
            return None;
        }
        // Authenticated device/speaker binding: the verified speaker record must name
        // this very utterance and device, and the device must be permitted here.
        if text(speaker, "utterance")? != utterance
            || text(speaker, "device_id")? != device
            || text(speaker, "person_id").is_none()
            || text(speaker, "reference").is_none()
            || !self.permitted_devices.iter().any(|d| d == device)
        {
            return None;
        }
        Some(Turn {
            text: text(heard, "text")?.to_owned(),
        })
    }

    fn is_terminal(&self, _: &Turn) -> bool {
        false
    }

    /// Shadow: no action, ever.
    fn decide(
        &self,
        _: &Turn,
        _: Option<&mut Reply>,
        _: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        Ok(None)
    }

    fn fallback(&self, _: &Turn) -> Option<Command> {
        None
    }

    fn wants_plan(&self, _: &Turn, _: Option<&Reply>) -> bool {
        true
    }

    fn plan_request(&self, turn: &Turn) -> Map<String, Value> {
        let mut prompt = String::from(
            "Shadow reply. Answer in one short sentence as JSON {\"text\":..,\"expression\":..}.\n",
        );
        for hit in query(&self.memory, &turn.text, self.hits) {
            // Record text is bounded by the corpus parser; the prompt stays far under the
            // provider's configured byte cap.
            prompt.push_str("memory: ");
            prompt.push_str(&hit.text);
            prompt.push('\n');
        }
        prompt.push_str("user: ");
        let room = 3000usize.saturating_sub(prompt.len());
        let mut end = turn.text.len().min(room);
        while !turn.text.is_char_boundary(end) {
            end -= 1;
        }
        prompt.push_str(&turn.text[..end]);
        let mut map = Map::new();
        map.insert("prompt".into(), json!(prompt));
        map
    }

    fn plan_correlation_id(&self, _: &Turn, event_correlation: &str) -> Option<String> {
        Some(event_correlation.to_owned())
    }

    /// The provider's text must itself be the closed reply JSON; anything else is a
    /// rejected plan (counted, backed off), never a partially trusted reply.
    fn parse_plan(&self, output: &Value) -> Option<Reply> {
        let reply: Reply = serde_json::from_str(output.get("text")?.as_str()?).ok()?;
        (!reply.text.is_empty()
            && reply.text.len() <= MAX_REPLY_BYTES
            && EXPRESSIONS.contains(&reply.expression.as_str()))
        .then_some(reply)
    }

    fn plan_finished(&self, _: &Turn, _: &Reply) -> bool {
        false
    }
}

fn load<H: Host>(ctx: &mut Context<'_, H>) -> Result<(GuestConfig, Vec<Record>), HostError> {
    let config: GuestConfig = serde_json::from_slice(
        &ctx.read_file(CONFIG_PATH)?
            .ok_or(HostError::InvalidArgument)?,
    )
    .map_err(|_| HostError::InvalidArgument)?;
    let corpus = ctx.read_file(MEMORY_PATH)?.unwrap_or_default();
    let memory = coglet_memory::parse(&corpus).map_err(|_| HostError::InvalidArgument)?;
    Ok((config, memory))
}

/// Build the loop for one step from the pinned inputs (shared by the guest and tests).
pub fn shadow_loop(config: GuestConfig, memory: Vec<Record>) -> FastLoop<Shadow> {
    let router = config.router.clone();
    let fast = Config {
        coglet: config.coglet.clone(),
        llm_sender: router.clone(),
        route: config.route.clone(),
        tick_budget: 64,
        plan_ttl_ticks: 1 << 20,
        plan_timeout_ticks: 1 << 20,
        backoff_ticks: 1,
        action_deadline_us: 1_000_000,
        state_path: "/data/fast-loop.json".into(),
    };
    FastLoop::new(
        Shadow {
            permitted_devices: config.permitted_devices,
            memory,
            hits: config.memory_hits,
        },
        fast,
    )
    .with_inbox_observations(router)
}

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let (config, memory) = load(ctx)?;
    shadow_loop(config, memory).wake(ctx, events)
}
