use coglet_fast_loop::watches::{Expr, Law, Rules, Step, Watch, WatchesLoop};
use coglet_fast_loop::{Budget, Command, Config, Controller, Exhausted, json_to_cbor};
use coglet_guest_rust::{Context, Event, Host, HostError, LogEntry, coglet};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const INSTALL: &str = "/code/standing-rules.json";
pub const STATE: &str = "/data/standing-rules.json";
pub const RULE_STATE: &str = "/data/standing-rules.json.rules";
pub const CURSOR: &str = "/data/standing-rules-inbox.json";
pub const INBOX: &str = "/data/inbox.jsonl";
pub const CHANGE: &str = "standing.rules";
const LIMIT: usize = 64 * 1024;
const MAX_RULES: usize = 16;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub coglet: String,
    pub observer: String,
    pub observation_kind: String,
    pub writer: String,
    pub gateway: String,
    pub route: String,
    pub actions: Vec<String>,
    pub writable_verbs: Vec<String>,
    pub watches: Vec<Watch>,
    pub laws: Vec<Law>,
    /// Explicit opt-in; legacy installs expose no relation functions.
    #[serde(default)]
    pub kernels: Vec<Relation>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Relation {
    #[serde(rename = "distanceSquared")]
    DistanceSquared,
    #[serde(rename = "isNear")]
    IsNear,
    #[serde(rename = "isApproaching")]
    IsApproaching,
}
impl Relation {
    fn name(self) -> &'static str {
        match self {
            Self::DistanceSquared => "distanceSquared",
            Self::IsNear => "isNear",
            Self::IsApproaching => "isApproaching",
        }
    }
}
/// Read-only integer geometry. Positions are exactly [x,y,z] signed i64s.
/// All results/intermediates must fit i64; overflowing geometry is invalid.
#[derive(Clone)]
pub struct SpatialKernels(Vec<Relation>);
impl coglet_fast_loop::watches::Kernels for SpatialKernels {
    fn call(
        &self,
        name: &str,
        args: &[Value],
        b: &mut Budget,
    ) -> Result<Value, coglet_fast_loop::watches::EvalError> {
        use coglet_fast_loop::watches::EvalError as E;
        // Charge the bounded registry search before inspecting any entries.
        b.charge(3)?;
        let relation = self
            .0
            .iter()
            .take(3)
            .find(|r| r.name() == name)
            .ok_or_else(|| E::MissingKernel(name.into()))?;
        let arity = match relation {
            Relation::DistanceSquared => 2,
            Relation::IsNear => 3,
            Relation::IsApproaching => 4,
        };
        // Fixed worst-case cost covers shape checks, coordinates, checked arithmetic
        // and comparisons. Paid even for malformed inputs; no data-sized traversal.
        b.charge(64)?;
        if args.len() != arity {
            return Err(E::Invalid);
        }
        fn point(v: &Value) -> Result<[i64; 3], E> {
            let a = v.as_array().filter(|a| a.len() == 3).ok_or(E::Invalid)?;
            Ok([
                a[0].as_i64().ok_or(E::Invalid)?,
                a[1].as_i64().ok_or(E::Invalid)?,
                a[2].as_i64().ok_or(E::Invalid)?,
            ])
        }
        fn distance(a: &Value, c: &Value) -> Result<i64, E> {
            let (a, c) = (point(a)?, point(c)?);
            let mut total = 0i64;
            for i in 0..3 {
                let d = a[i].checked_sub(c[i]).ok_or(E::Invalid)?;
                total = total
                    .checked_add(d.checked_mul(d).ok_or(E::Invalid)?)
                    .ok_or(E::Invalid)?;
            }
            Ok(total)
        }
        let d = distance(&args[0], &args[1])?;
        Ok(match relation {
            Relation::DistanceSquared => json!(d),
            Relation::IsNear => {
                let radius = args[2].as_i64().filter(|r| *r >= 0).ok_or(E::Invalid)?;
                json!(d <= radius.checked_mul(radius).ok_or(E::Invalid)?)
            }
            // a,b now then a,b previously from the same recorded observation.
            // Strictly closer squared distance; equal is not approach.
            Relation::IsApproaching => json!(d < distance(&args[2], &args[3])?),
        })
    }
}
fn bounded(value: &impl Serialize, limit: usize) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= limit)
}
fn name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64
}
fn expression(expr: &Expr) -> bool {
    bounded(expr, 4096)
}
impl Installed {
    fn action(&self, step: &Step) -> bool {
        matches!(step, Step::Act { capability, args }
            if self.actions.contains(capability) && bounded(args, 4096)
            && json_to_cbor(&json!(args)).is_ok())
    }
    fn watch(&self, watch: &Watch) -> bool {
        name(&watch.name) && watch.every > 0 && watch.epsilon <= 1000 && expression(&watch.expr)
    }
    fn law(&self, law: &Law) -> bool {
        name(&law.name)
            && expression(&law.watch)
            && law.until.as_ref().is_none_or(expression)
            && !law.program.is_empty()
            && law.program.len() <= 8
            && law.program.iter().all(|step| self.action(step))
    }
    fn valid(&self) -> bool {
        let names: Vec<_> = self
            .watches
            .iter()
            .map(|watch| &watch.name)
            .chain(self.laws.iter().map(|law| &law.name))
            .collect();
        let valid_id = |id: &str| {
            coglet_types::validate("common::coglet-id", &coglet_types::Value::Text(id.into()))
                .is_ok()
        };
        valid_id(&self.coglet)
            && name(&self.route)
            && name(&self.observation_kind)
            && !self.observation_kind.starts_with("runtime.")
            && [&self.observer, &self.writer, &self.gateway]
                .iter()
                .all(|id| {
                    coglet_types::validate(
                        "common::source-id",
                        &coglet_types::Value::Text(id.to_string()),
                    )
                    .is_ok()
                })
            && self.kernels.len() <= 3
            && self
                .kernels
                .iter()
                .enumerate()
                .all(|(i, r)| !self.kernels[..i].contains(r))
            && names.len() <= MAX_RULES
            && names.iter().collect::<BTreeSet<_>>().len() == names.len()
            && self.actions.len() <= 16
            && self.actions.iter().all(|cap| {
                name(cap)
                    && cap != "llm.complete"
                    && !cap.starts_with("runtime.")
                    && coglet_types::validate(
                        "common::capability-name",
                        &coglet_types::Value::Text(cap.clone()),
                    )
                    .is_ok()
            })
            && self
                .writable_verbs
                .iter()
                .all(|verb| matches!(verb.as_str(), "watch" | "unwatch" | "law" | "unlaw"))
            && self.watches.iter().all(|watch| self.watch(watch))
            && self.laws.iter().all(|law| self.law(law))
    }
    fn change(&self, step: &Step) -> bool {
        let target = match step {
            Step::Watch { watch } if self.watch(watch) => &watch.name,
            Step::Law { law } if self.law(law) => &law.name,
            Step::Unwatch { name: target } | Step::Unlaw { name: target } if name(target) => target,
            _ => return false,
        };
        !self.watches.iter().any(|watch| &watch.name == target)
            && !self.laws.iter().any(|law| &law.name == target)
    }
    pub fn driver(&self) -> WatchesLoop<Reference, SpatialKernels> {
        WatchesLoop {
            controller: Reference(self.clone()),
            kernels: SpatialKernels(self.kernels.clone()),
            rules: Rules {
                pinned_watches: self.watches.clone(),
                pinned_laws: self.laws.clone(),
                writable_verbs: self.writable_verbs.clone(),
            },
            config: Config {
                coglet: self.coglet.clone(),
                llm_sender: self.gateway.clone(),
                route: self.route.clone(),
                tick_budget: 100_000,
                plan_ttl_ticks: 64,
                plan_timeout_ticks: 64,
                backoff_ticks: 4,
                action_deadline_us: 1_000_000,
                state_path: STATE.into(),
            },
        }
    }
}
pub struct Reference(Installed);
impl Controller for Reference {
    type Plan = Step;
    type Obs = Value;
    fn observation_kind(&self) -> &str {
        &self.0.observation_kind
    }
    fn parse_observation(&self, payload: &Value) -> Option<Value> {
        (payload.is_object() && bounded(payload, 8192)).then(|| payload.clone())
    }
    fn is_terminal(&self, _: &Value) -> bool {
        false
    }
    fn decide(
        &self,
        _: &Value,
        plan: Option<&mut Step>,
        budget: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        budget.charge(1)?;
        Ok(plan
            .filter(|step| self.0.action(step))
            .and_then(|step| match step {
                Step::Act { capability, args } => Some(Command {
                    capability: capability.clone(),
                    args: args.clone(),
                }),
                _ => None,
            }))
    }
    fn fallback(&self, _: &Value) -> Option<Command> {
        None
    }
    fn wants_plan(&self, _: &Value, _: Option<&Step>) -> bool {
        false
    }
    fn plan_request(&self, observation: &Value) -> Map<String, Value> {
        Map::from_iter([(
            "prompt".into(),
            json!(format!(
                "Return only one JSON action: {{\"verb\":\"Act\",\"capability\":\"installed action name\",\"args\":{{}}}}. Installed actions: {}. Observation: {}",
                serde_json::to_string(&self.0.actions).expect("actions serialize"),
                observation
            )),
        )])
    }
    fn parse_plan(&self, output: &Value) -> Option<Step> {
        let step = if let Some(text) = output.get("text") {
            let text = text.as_str()?;
            if text.len() > 8192 {
                return None;
            }
            serde_json::from_str(text).ok()?
        } else {
            if !bounded(output, 8192) {
                return None;
            }
            serde_json::from_value(output.clone()).ok()?
        };
        self.0.action(&step).then_some(step)
    }
    fn plan_finished(&self, _: &Value, _: &Step) -> bool {
        true
    }
}
fn read<H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, HostError> {
    let bytes = ctx.read_file_range(path, 0, limit + 1)?;
    if bytes.as_ref().is_some_and(|bytes| bytes.len() > limit) {
        return Err(HostError::ResourceExhausted);
    }
    Ok(bytes)
}
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, HostError> {
    serde_json::from_slice(bytes).map_err(|_| HostError::InvalidArgument)
}
#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    index: u64,
    offset: u64,
}
fn check_state<H: Host>(ctx: &mut Context<'_, H>, installed: &Installed) -> Result<(), HostError> {
    read(ctx, STATE, LIMIT)?;
    if let Some(bytes) = read(ctx, RULE_STATE, LIMIT)? {
        let state: Value = decode(&bytes)?;
        for key in ["watches", "laws", "watch_memory", "law_memory"] {
            if state[key]
                .as_object()
                .is_none_or(|map| map.len() > 2 * MAX_RULES)
            {
                return Err(HostError::ResourceExhausted);
            }
        }
        for (key, value) in state["watches"].as_object().unwrap() {
            let watch: Watch =
                serde_json::from_value(value.clone()).map_err(|_| HostError::InvalidArgument)?;
            if key != &watch.name || !installed.change(&Step::Watch { watch }) {
                return Err(HostError::PermissionDenied);
            }
        }
        for (key, value) in state["laws"].as_object().unwrap() {
            let law: Box<Law> =
                serde_json::from_value(value.clone()).map_err(|_| HostError::InvalidArgument)?;
            if key != &law.name || !installed.change(&Step::Law { law }) {
                return Err(HostError::PermissionDenied);
            }
        }
    }
    Ok(())
}
#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let installed: Installed =
        decode(&read(ctx, INSTALL, LIMIT)?.ok_or(HostError::InvalidArgument)?)?;
    if !installed.valid() || events.len() > 32 {
        return Err(HostError::InvalidArgument);
    }
    check_state(ctx, &installed)?;
    let driver = installed.driver();
    let mut cursor: Cursor = read(ctx, CURSOR, 256)?
        .map(|bytes| decode(&bytes))
        .transpose()?
        .unwrap_or_default();
    let mut accepted = Vec::new();
    let mut remaining_rows = 32;
    for event in events {
        if event.kind == "runtime.inbox" {
            if event.source != installed.coglet {
                return Err(HostError::PermissionDenied);
            }
            let upto = event
                .payload
                .get("index")
                .and_then(|value| value.as_integer())
                .and_then(|value| u64::try_from(value).ok())
                .ok_or(HostError::InvalidArgument)?;
            let id = event
                .payload
                .get("id")
                .and_then(|value| value.as_text())
                .ok_or(HostError::InvalidArgument)?;
            read(ctx, INBOX, coglet_fast_loop::MAX_INBOX_BYTES)?;
            if upto >= cursor.index {
                let count = upto - cursor.index + 1;
                if count > remaining_rows {
                    return Err(HostError::ResourceExhausted);
                }
                remaining_rows -= count;
                let rows =
                    coglet_fast_loop::inbox::read_rows(ctx, cursor.offset, cursor.index, upto)?;
                if rows.last().is_none_or(|(row, _)| row["id"] != id) {
                    return Err(HostError::InvalidArgument);
                }
                for (row, offset) in rows {
                    if row["event"]["kind"] == CHANGE {
                        let step: Option<Step> =
                            serde_json::from_value(row["event"]["payload"].clone()).ok();
                        let permitted = row["sender"] == installed.writer
                            && step.as_ref().is_some_and(|step| installed.change(step));
                        if permitted {
                            let _ = driver.apply_step(ctx, step.as_ref().unwrap())?;
                            check_state(ctx, &installed)?;
                        } else {
                            ctx.log(&LogEntry {
                                level: "warn".into(),
                                message: "standing rule rejected".into(),
                                fields: Default::default(),
                            })?;
                        }
                    }
                    cursor.index = cursor
                        .index
                        .checked_add(1)
                        .ok_or(HostError::ResourceExhausted)?;
                    cursor.offset = offset;
                }
            }
            accepted.push(event.clone());
        } else if event.kind == installed.observation_kind && event.source == installed.observer {
            accepted.push(event.clone());
        }
    }
    driver.wake(ctx, &accepted)?;
    check_state(ctx, &installed)?;
    ctx.write_file(
        CURSOR,
        &serde_json::to_vec(&cursor).map_err(|_| HostError::InvalidArgument)?,
    )
}
