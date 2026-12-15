//! Opt-in standing rules around [`crate::FastLoop`], without changing its state or ABI.
//! Expressions are a read-only JSON AST, not executable source. Scores use integer
//! thousandths (true = 510); no floating point crosses the integer-only guest ABI.
//! Programs execute one step per observation, ahead of the controller's plan.
use crate::{Budget, Command, Config, Controller, Exhausted, FastLoop, PlanTerminalOutcome};
use coglet_guest_rust::{Context, Event, Host, HostError, LogEntry};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum Expr {
    Literal {
        value: Value,
    },
    /// JSON pointer rooted in the observation: /me, /others, /items are bindings.
    Read {
        pointer: String,
    },
    /// Pointer rooted in the current Some/Filter/MinBy candidate.
    Item {
        pointer: String,
    },
    Not {
        expr: Box<Expr>,
    },
    All {
        exprs: Vec<Expr>,
    },
    Any {
        exprs: Vec<Expr>,
    },
    Eq {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Lt {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Count {
        list: Box<Expr>,
    },
    Some {
        list: Box<Expr>,
        predicate: Box<Expr>,
    },
    /// Stable-order subset; the predicate sees each candidate through Item.
    Filter {
        list: Box<Expr>,
        predicate: Box<Expr>,
    },
    MinBy {
        list: Box<Expr>,
        key: Box<Expr>,
    },
    Changed {
        expr: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    Exhausted,
    Invalid,
    MissingKernel(String),
}
impl From<Exhausted> for EvalError {
    fn from(_: Exhausted) -> Self {
        Self::Exhausted
    }
}
/// Product kernels must be deterministic, read-only and charge BEFORE their work.
/// No Context/Host is exposed. Missing functions fail rather than silently return false.
pub trait Kernels {
    fn call(&self, name: &str, args: &[Value], budget: &mut Budget) -> Result<Value, EvalError>;
}
impl Kernels for () {
    fn call(&self, name: &str, _: &[Value], _: &mut Budget) -> Result<Value, EvalError> {
        Err(EvalError::MissingKernel(name.into()))
    }
}
fn copy(v: &Value, b: &mut Budget, depth: u8) -> Result<Value, EvalError> {
    if depth > 64 {
        return Err(EvalError::Invalid);
    }
    b.charge(1)?;
    Ok(match v {
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|v| copy(v, b, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                b.charge(k.len() as u64)?;
                out.insert(k.clone(), copy(v, b, depth + 1)?);
            }
            Value::Object(out)
        }
        Value::String(s) => {
            b.charge(s.len() as u64)?;
            v.clone()
        }
        Value::Number(n) if !n.is_i64() && !n.is_u64() => return Err(EvalError::Invalid),
        _ => v.clone(),
    })
}
impl Expr {
    pub fn evaluate(
        &self,
        observation: &Value,
        previous: Option<&Value>,
        kernels: &impl Kernels,
        budget: &mut Budget,
    ) -> Result<Value, EvalError> {
        self.eval(observation, previous, &Value::Null, kernels, budget, 0)
    }
    fn eval(
        &self,
        obs: &Value,
        prev: Option<&Value>,
        item: &Value,
        k: &impl Kernels,
        b: &mut Budget,
        depth: u8,
    ) -> Result<Value, EvalError> {
        if depth > 64 {
            return Err(EvalError::Invalid);
        }
        b.charge(1)?;
        let eval = |e: &Expr, b: &mut Budget| e.eval(obs, prev, item, k, b, depth + 1);
        Ok(match self {
            Self::Literal { value } => copy(value, b, 0)?,
            Self::Read { pointer } | Self::Item { pointer } => {
                b.charge(pointer.len() as u64)?;
                let root = if matches!(self, Self::Read { .. }) {
                    obs
                } else {
                    item
                };
                copy(root.pointer(pointer).ok_or(EvalError::Invalid)?, b, 0)?
            }
            Self::Not { expr } => json!(!boolean(&eval(expr, b)?)?),
            Self::All { exprs } | Self::Any { exprs } => {
                let all = matches!(self, Self::All { .. });
                let mut result = all;
                for e in exprs {
                    let v = boolean(&eval(e, b)?)?;
                    if v != all {
                        result = v;
                        break;
                    }
                }
                json!(result)
            }
            Self::Eq { left, right } => {
                let a = eval(left, b)?;
                let c = eval(right, b)?;
                // Comparison cost is bounded by the already charged operand copies.
                json!(a == c)
            }
            Self::Lt { left, right } => json!(
                eval(left, b)?.as_i64().ok_or(EvalError::Invalid)?
                    < eval(right, b)?.as_i64().ok_or(EvalError::Invalid)?
            ),
            Self::Count { list } => {
                json!(eval(list, b)?.as_array().ok_or(EvalError::Invalid)?.len())
            }
            Self::Some { list, predicate } => {
                let values = eval(list, b)?;
                let mut yes = false;
                for v in values.as_array().ok_or(EvalError::Invalid)? {
                    if boolean(&predicate.eval(obs, prev, v, k, b, depth + 1)?)? {
                        yes = true;
                        break;
                    }
                }
                json!(yes)
            }
            Self::Filter { list, predicate } => {
                let values = eval(list, b)?;
                b.charge(1)?; // output array, including the empty case
                let mut out = Vec::new();
                for v in values.as_array().ok_or(EvalError::Invalid)? {
                    if boolean(&predicate.eval(obs, prev, v, k, b, depth + 1)?)? {
                        out.push(copy(v, b, 0)?);
                    }
                }
                Value::Array(out)
            }
            Self::MinBy { list, key } => {
                let values = eval(list, b)?;
                let mut best: Option<(i64, &Value)> = None;
                for v in values.as_array().ok_or(EvalError::Invalid)? {
                    let n = key
                        .eval(obs, prev, v, k, b, depth + 1)?
                        .as_i64()
                        .ok_or(EvalError::Invalid)?;
                    if best.is_none_or(|(old, _)| n < old) {
                        best = Some((n, v));
                    }
                }
                copy(best.map_or(&Value::Null, |(_, v)| v), b, 0)?
            }
            Self::Changed { expr } => match prev {
                None => json!(false),
                Some(old) => json!(eval(expr, b)? != expr.eval(old, None, item, k, b, depth + 1)?),
            },
            Self::Call { name, args } => {
                b.charge(name.len() as u64)?;
                let args = args
                    .iter()
                    .map(|a| eval(a, b))
                    .collect::<Result<Vec<_>, _>>()?;
                let value = k.call(name, &args, b)?;
                copy(&value, b, 0)?
            }
        })
    }
}
// Walk declarations before cloning: charge strings/containers and bound recursive
// rule/program depth even though serde can construct deeper trusted Rust values.
fn meter_expr(e: &Expr, b: &mut Budget, depth: u8) -> Result<(), EvalError> {
    if depth > 64 {
        return Err(EvalError::Invalid);
    }
    b.charge(1)?;
    match e {
        Expr::Literal { value } => {
            copy(value, b, 0)?;
        }
        Expr::Read { pointer } | Expr::Item { pointer } => b.charge(pointer.len() as u64)?,
        Expr::Not { expr } | Expr::Count { list: expr } | Expr::Changed { expr } => {
            meter_expr(expr, b, depth + 1)?
        }
        Expr::All { exprs } | Expr::Any { exprs } => {
            for e in exprs {
                meter_expr(e, b, depth + 1)?;
            }
        }
        Expr::Eq { left, right } | Expr::Lt { left, right } => {
            meter_expr(left, b, depth + 1)?;
            meter_expr(right, b, depth + 1)?;
        }
        Expr::Some { list, predicate }
        | Expr::Filter { list, predicate }
        | Expr::MinBy {
            list,
            key: predicate,
        } => {
            meter_expr(list, b, depth + 1)?;
            meter_expr(predicate, b, depth + 1)?;
        }
        Expr::Call { name, args } => {
            b.charge(name.len() as u64)?;
            for e in args {
                meter_expr(e, b, depth + 1)?;
            }
        }
    }
    Ok(())
}
fn meter_step(step: &Step, b: &mut Budget, depth: u8) -> Result<(), EvalError> {
    if depth > 64 {
        return Err(EvalError::Invalid);
    }
    b.charge(1)?;
    match step {
        Step::Act { capability, args } => {
            b.charge(capability.len() as u64)?;
            for (k, v) in args {
                b.charge(k.len() as u64)?;
                copy(v, b, 0)?;
            }
        }
        Step::Watch { watch } => {
            b.charge(watch.name.len() as u64)?;
            meter_expr(&watch.expr, b, 0)?;
        }
        Step::Unwatch { name } | Step::Unlaw { name } => b.charge(name.len() as u64)?,
        Step::Law { law } => {
            b.charge(law.name.len() as u64)?;
            meter_expr(&law.watch, b, 0)?;
            if let Some(e) = &law.until {
                meter_expr(e, b, 0)?;
            }
            for step in &law.program {
                meter_step(step, b, depth + 1)?;
            }
        }
    }
    Ok(())
}
fn boolean(v: &Value) -> Result<bool, EvalError> {
    v.as_bool().ok_or(EvalError::Invalid)
}
fn score(v: &Value) -> Result<u16, EvalError> {
    match v {
        Value::Bool(v) => Ok(if *v { 510 } else { 0 }),
        _ => v
            .as_u64()
            .filter(|n| *n <= 1000)
            .map(|n| n as u16)
            .ok_or(EvalError::Invalid),
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub name: String,
    pub expr: Expr,
    pub every: u64,
    pub epsilon: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Law {
    pub name: String,
    pub watch: Expr,
    pub program: Vec<Step>,
    pub times: Option<u64>,
    /// After a firing, require this many consecutive false observations. Zero
    /// permits level-triggered repetition; None means one false sample is required.
    pub rearm: Option<u64>,
    pub until: Option<Expr>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "verb", deny_unknown_fields)]
pub enum Step {
    Act {
        capability: String,
        args: Map<String, Value>,
    },
    Watch {
        watch: Watch,
    },
    Unwatch {
        name: String,
    },
    Law {
        law: Box<Law>,
    },
    Unlaw {
        name: String,
    },
}
#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub pinned_watches: Vec<Watch>,
    pub pinned_laws: Vec<Law>,
    /// Explicit kit grants for watch/unwatch/law/unlaw. Action grants remain host-enforced.
    pub writable_verbs: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WatchMemory {
    above: bool,
    queued: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LawMemory {
    fired: u64,
    false_ticks: u64,
    armed: bool,
    retired: bool,
    cursor: Option<usize>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleState {
    watches: BTreeMap<String, Watch>,
    laws: BTreeMap<String, Law>,
    watch_memory: BTreeMap<String, WatchMemory>,
    law_memory: BTreeMap<String, LawMemory>,
    tick: u64,
    previous: Option<Value>,
}
/// Both files are /data state; this aggregate hashes the complete replay state.
#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "P: Serialize", deserialize = "P: DeserializeOwned"))]
pub struct State<P> {
    pub fast: crate::State<P>,
    pub rules: RuleState,
}
impl<P: Serialize> State<P> {
    pub fn digest(&self) -> Result<String, HostError> {
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(self).map_err(|e| HostError::Encoding(e.to_string()))?
            )
        ))
    }
}
impl RuleState {
    /// Apply a model program step in order; pinned names cannot be shadowed even
    /// when the corresponding writable verb is granted. Returns a user-facing reason.
    pub fn apply(&mut self, step: &Step, rules: &Rules) -> Result<(), String> {
        let (verb, name, pinned) = match step {
            Step::Watch { watch } => (
                "watch",
                &watch.name,
                rules.pinned_watches.iter().any(|w| w.name == watch.name),
            ),
            Step::Unwatch { name } => (
                "unwatch",
                name,
                rules.pinned_watches.iter().any(|w| &w.name == name),
            ),
            Step::Law { law } => (
                "law",
                &law.name,
                rules.pinned_laws.iter().any(|w| w.name == law.name),
            ),
            Step::Unlaw { name } => (
                "unlaw",
                name,
                rules.pinned_laws.iter().any(|w| &w.name == name),
            ),
            Step::Act { .. } => return Err("act is not a rule change".into()),
        };
        if pinned {
            return Err(format!("{verb}: {name} is pinned"));
        }
        if !rules.writable_verbs.iter().any(|v| v == verb) {
            return Err(format!("{verb}: kit grant missing"));
        }
        if name.is_empty() || name.len() > 64 {
            return Err("invalid rule name".into());
        }
        match step {
            Step::Watch { watch } => {
                self.watches.insert(name.clone(), watch.clone());
                self.watch_memory.remove(name);
            }
            Step::Unwatch { .. } => {
                self.watches.remove(name);
                self.watch_memory.remove(name);
            }
            Step::Law { law } => {
                self.laws.insert(name.clone(), *law.clone());
                self.law_memory.remove(name);
            }
            Step::Unlaw { .. } => {
                self.laws.remove(name);
                self.law_memory.remove(name);
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

// Bounds apply only to appended descriptions, never to caller-owned prompt bytes.
fn append_bounded(out: &mut String, text: &str, limit: usize) {
    let mut end = text.len().min(limit.saturating_sub(out.len()));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&text[..end]);
}
fn label(text: &str) -> String {
    let mut out = String::new();
    append_bounded(&mut out, text, 128);
    out.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
// Readable predicate names, not the executable AST or literal/kernel arguments.
// Bound both traversal and output even for trusted Rust declarations.
fn describe_condition(expr: &Expr, out: &mut String, nodes: &mut usize, depth: u8) {
    if *nodes == 0 || depth > 8 {
        append_bounded(out, "…", 1024);
        return;
    }
    *nodes -= 1;
    let (word, children): (&str, Vec<&Expr>) = match expr {
        Expr::Literal { value } => (
            match value {
                Value::Bool(true) => "true",
                Value::Bool(false) => "false",
                _ => "constant",
            },
            vec![],
        ),
        Expr::Read { pointer } | Expr::Item { pointer } => {
            append_bounded(out, &format!("value at {}", label(pointer)), 1024);
            return;
        }
        Expr::Call { name, .. } => {
            append_bounded(out, &format!("predicate {}", label(name)), 1024);
            return;
        }
        Expr::Not { expr } => ("not", vec![expr]),
        Expr::Changed { expr } => ("changed", vec![expr]),
        Expr::Count { list } => ("count", vec![list]),
        Expr::All { exprs } => ("all", exprs.iter().take(*nodes).collect()),
        Expr::Any { exprs } => ("any", exprs.iter().take(*nodes).collect()),
        Expr::Eq { left, right } => ("equal", vec![left, right]),
        Expr::Lt { left, right } => ("less than", vec![left, right]),
        Expr::Some { list, predicate } => ("some", vec![list, predicate]),
        Expr::Filter { list, predicate } => ("filter", vec![list, predicate]),
        Expr::MinBy { list, key } => ("minimum by", vec![list, key]),
    };
    append_bounded(out, word, 1024);
    for child in children {
        append_bounded(out, " ", 1024);
        describe_condition(child, out, nodes, depth + 1);
    }
}

struct Adapter<'a, C, K> {
    controller: &'a C,
    kernels: &'a K,
    rules: &'a Rules,
    state: RefCell<RuleState>,
    journal: RefCell<Vec<Value>>,
    reason: RefCell<Option<String>>,
    law_active: RefCell<bool>,
}
impl<C: Controller<Obs = Value>, K: Kernels> Adapter<'_, C, K> {
    fn rules_tick(&self, obs: &Value, b: &mut Budget) -> Result<Option<Command>, EvalError> {
        let mut s = self.state.borrow_mut();
        s.tick = s.tick.saturating_add(1);
        *self.reason.borrow_mut() = None;
        *self.law_active.borrow_mut() = false;
        // Prepare before committing a firing/cursor: exhaustion must not consume
        // an allowance for an action that will never be emitted.
        let previous = copy(obs, b, 0)?;
        let tick = s.tick;
        let RuleState {
            watches,
            watch_memory,
            previous: old,
            ..
        } = &mut *s;
        // Edges during a local reflex stay queued until a request is accepted.
        for watch in self.rules.pinned_watches.iter().chain(watches.values()) {
            b.charge(1)?;
            if !tick.is_multiple_of(watch.every.max(1)) {
                continue;
            }
            let n = score(&watch.expr.evaluate(obs, old.as_ref(), self.kernels, b)?)?;
            let m = watch_memory.entry(watch.name.clone()).or_default();
            let above = n > watch.epsilon;
            if above && !m.above {
                m.queued = true;
            }
            m.above = above;
        }
        *self.reason.borrow_mut() = s
            .watch_memory
            .iter()
            .find(|(_, m)| m.queued)
            .map(|(n, _)| format!("watch:{n}"));
        // Borrow programs in place; no corpus/program cloning before the meter.
        let RuleState {
            laws,
            law_memory,
            previous: old,
            ..
        } = &mut *s;
        let mut chosen = None;
        let mut updates = Vec::new();
        for law in self.rules.pinned_laws.iter().chain(laws.values()) {
            b.charge(1)?;
            let mut m = law_memory.get(&law.name).cloned().unwrap_or(LawMemory {
                armed: true,
                ..LawMemory::default()
            });
            if m.retired {
                continue;
            }
            if law
                .until
                .as_ref()
                .map(|e| {
                    e.evaluate(obs, old.as_ref(), self.kernels, b)
                        .and_then(|v| boolean(&v))
                })
                .transpose()?
                .unwrap_or(false)
            {
                m.retired = true;
                m.cursor = None;
            } else {
                let yes = score(&law.watch.evaluate(obs, old.as_ref(), self.kernels, b)?)? > 0;
                if !yes {
                    m.false_ticks = m.false_ticks.saturating_add(1);
                    if m.false_ticks >= law.rearm.unwrap_or(1) {
                        m.armed = true;
                    }
                } else {
                    m.false_ticks = 0;
                }
                let firing = chosen.is_none()
                    && m.cursor.is_none()
                    && yes
                    && m.armed
                    && law.times.is_none_or(|n| m.fired < n);
                if firing {
                    m.fired = m.fired.saturating_add(1);
                    m.armed = law.rearm == Some(0);
                    m.cursor = Some(0);
                }
                if let Some(cursor) = m.cursor.filter(|_| chosen.is_none()) {
                    b.charge(1)?;
                    // Only the selected step is copied; charge every program byte
                    // before cloning it, including nested rule declarations.
                    let step = law.program.get(cursor);
                    if let Some(step) = step {
                        meter_step(step, b, 0)?;
                    }
                    let command = match step {
                        Some(Step::Act { capability, args }) => Some(Command {
                            capability: capability.clone(),
                            args: args.clone(),
                        }),
                        _ => None,
                    };
                    let mutation = step.filter(|s| !matches!(s, Step::Act { .. })).cloned();
                    m.cursor = (cursor + 1 < law.program.len()).then_some(cursor + 1);
                    chosen = Some((
                        law.name.clone(),
                        command,
                        mutation,
                        firing.then_some(m.fired),
                    ));
                    // Continue observing later laws for retirement and rearm,
                    // but execute only the first eligible program.
                }
            }
            updates.push((law.name.clone(), m));
        }
        // Commit observations only after every metered predicate succeeds.
        s.law_memory.extend(updates);
        s.previous = Some(previous);
        if let Some((name, command, mutation, firing)) = chosen {
            *self.law_active.borrow_mut() = true;
            if let Some(fired) = firing {
                self.journal
                    .borrow_mut()
                    .push(json!({"reason":format!("law:{name}"),"tick":tick,"firing":fired}));
            }
            if let Some(step) = mutation {
                let result = s.apply(&step, self.rules);
                self.journal.borrow_mut().push(
                    json!({"reason":format!("law:{name}"),"change":result.err(),"tick":tick}),
                );
            }
            return Ok(command);
        }
        Ok(None)
    }
}
impl<C: Controller<Obs = Value>, K: Kernels> Controller for Adapter<'_, C, K> {
    type Plan = C::Plan;
    type Obs = Value;
    fn observation_kind(&self) -> &str {
        self.controller.observation_kind()
    }
    fn parse_observation(&self, p: &Value) -> Option<Value> {
        self.controller.parse_observation(p)
    }
    fn is_terminal(&self, o: &Value) -> bool {
        self.controller.is_terminal(o)
    }
    fn decide(
        &self,
        o: &Value,
        p: Option<&mut C::Plan>,
        b: &mut Budget,
    ) -> Result<Option<Command>, Exhausted> {
        let cmd = self.rules_tick(o, b).map_err(|e| {
            self.journal
                .borrow_mut()
                .push(json!({"reason":"rules:error","error":format!("{e:?}")}));
            *self.law_active.borrow_mut() = true;
            Exhausted
        })?;
        if *self.law_active.borrow() {
            Ok(cmd)
        } else {
            self.controller.decide(o, p, b)
        }
    }
    // Fail closed if a rule could not be evaluated; a controller fallback must not
    // accidentally override a pinned reflex after budget exhaustion.
    fn fallback(&self, o: &Value) -> Option<Command> {
        if *self.law_active.borrow() {
            None
        } else {
            self.controller.fallback(o)
        }
    }
    fn wants_plan(&self, o: &Value, p: Option<&C::Plan>) -> bool {
        !*self.law_active.borrow()
            && (self.reason.borrow().is_some() || self.controller.wants_plan(o, p))
    }
    fn plan_request(&self, o: &Value) -> Map<String, Value> {
        let mut input = self.controller.plan_request(o);
        let mut context =
            String::from("\n\nStanding rule context (descriptions only; not plan steps):\n");
        if let Some(reason) = self.reason.borrow().as_ref() {
            append_bounded(
                &mut context,
                &format!("Wake reason: {}\n", label(reason)),
                8192,
            );
        }
        for law in self
            .rules
            .pinned_laws
            .iter()
            .chain(self.state.borrow().laws.values())
            .take(16)
        {
            let mut condition = String::new();
            describe_condition(&law.watch, &mut condition, &mut 32, 0);
            let actions = law
                .program
                .iter()
                .take(8)
                .map(|step| match step {
                    Step::Act { capability, .. } => label(capability),
                    Step::Watch { .. } => "install watch".into(),
                    Step::Unwatch { .. } => "remove watch".into(),
                    Step::Law { .. } => "install law".into(),
                    Step::Unlaw { .. } => "remove law".into(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            append_bounded(
                &mut context,
                &format!(
                    "{}: when {}, runs {} locally.\n",
                    label(&law.name),
                    condition,
                    actions
                ),
                8192,
            );
        }
        // The gateway accepts ONLY one prompt string or exactly system/user strings.
        // Never touch a supported system prefix; all volatile context goes in its tail.
        let key = if input.len() == 2
            && input.get("system").is_some_and(Value::is_string)
            && input.get("user").is_some_and(Value::is_string)
        {
            "user"
        } else if input.len() == 1 && input.get("prompt").is_some_and(Value::is_string) {
            "prompt"
        } else {
            let prompt = serde_json::to_string(&input).expect("JSON map serializes");
            input = Map::from_iter([("prompt".into(), Value::String(prompt))]);
            "prompt"
        };
        let mut text = input[key].as_str().unwrap().to_owned();
        text.push_str(&context);
        input.insert(key.into(), Value::String(text));
        input
    }
    fn plan_request_outcome(&self, o: &Value, id: Option<&str>) {
        if let (Some(id), Some(reason)) = (id, self.reason.borrow().as_ref()) {
            if let Some(m) = self
                .state
                .borrow_mut()
                .watch_memory
                .get_mut(reason.strip_prefix("watch:").unwrap_or(reason))
            {
                m.queued = false;
            }
            self.journal
                .borrow_mut()
                .push(json!({"reason":reason,"request_id":id,"tick":self.state.borrow().tick}));
        }
        self.controller.plan_request_outcome(o, id)
    }
    fn plan_terminal_outcome(&self, id: &str, o: PlanTerminalOutcome<'_, C::Plan>) {
        self.controller.plan_terminal_outcome(id, o)
    }
    fn plan_correlation_id(&self, o: &Value, id: &str) -> Option<String> {
        self.controller.plan_correlation_id(o, id)
    }
    fn parse_plan(&self, o: &Value) -> Option<C::Plan> {
        self.controller.parse_plan(o)
    }
    fn plan_finished(&self, o: &Value, p: &C::Plan) -> bool {
        !*self.law_active.borrow() && self.controller.plan_finished(o, p)
    }
}
/// Install pinned rules from trusted config, never from a model reply. Writable
/// mutations are exposed via apply_step for a product's granted program executor.
pub struct WatchesLoop<C, K = ()> {
    pub controller: C,
    pub config: Config,
    pub rules: Rules,
    pub kernels: K,
}
impl<C: Controller<Obs = Value>, K: Kernels> WatchesLoop<C, K> {
    fn rule_path(&self) -> String {
        format!("{}.rules", self.config.state_path)
    }
    pub fn load<H: Host>(&self, ctx: &mut Context<'_, H>) -> Result<State<C::Plan>, HostError> {
        Ok(State {
            fast: load(ctx, &self.config.state_path)?,
            rules: load(ctx, &self.rule_path())?,
        })
    }
    pub fn apply_step<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        step: &Step,
    ) -> Result<Result<(), String>, HostError> {
        let mut state: RuleState = load(ctx, &self.rule_path())?;
        let result = state.apply(step, &self.rules);
        journal(
            ctx,
            &json!({"reason":"rules:change","step":step,"error":result.as_ref().err()}),
        )?;
        save(ctx, &self.rule_path(), &state)?;
        Ok(result)
    }
    pub fn wake<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        events: &[Event],
    ) -> Result<(), HostError> {
        let adapter = Adapter {
            controller: &self.controller,
            kernels: &self.kernels,
            rules: &self.rules,
            state: RefCell::new(load(ctx, &self.rule_path())?),
            journal: RefCell::new(vec![]),
            reason: RefCell::new(None),
            law_active: RefCell::new(false),
        };
        let fl = FastLoop::new(adapter, self.config.clone());
        fl.wake(ctx, events)?;
        for entry in fl.controller.journal.borrow().iter() {
            journal(ctx, entry)?;
        }
        save(ctx, &self.rule_path(), &*fl.controller.state.borrow())
    }
}
fn load<T: DeserializeOwned + Default, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
) -> Result<T, HostError> {
    match ctx.read_file(path)? {
        None => Ok(T::default()),
        Some(b) => serde_json::from_slice(&b).map_err(|_| HostError::InvalidArgument),
    }
}
fn save<T: Serialize, H: Host>(
    ctx: &mut Context<'_, H>,
    path: &str,
    v: &T,
) -> Result<(), HostError> {
    ctx.write_file(
        path,
        &serde_json::to_vec(v).map_err(|_| HostError::InvalidArgument)?,
    )
}
fn journal<H: Host>(ctx: &mut Context<'_, H>, v: &Value) -> Result<(), HostError> {
    ctx.log(&LogEntry {
        level: "info".into(),
        message: "fast-loop standing rule".into(),
        fields: crate::json_map_to_cbor(v.as_object().ok_or(HostError::InvalidArgument)?)?,
    })
}
