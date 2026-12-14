//! Optional, offline plan interpreter. Use `Machine` as a controller's serializable
//! plan/state; route authenticated outcomes and plan arrivals to `apply`. Effects
//! are requests, not authority: the controller still stages them through its Host.
//!
//! JSON is the complete grammar. Text accepts `verb({"arg":value}); next()`
//! (missing separators/closing final parenthesis, bare first string argument,
//! trailing commas and think prefixes are tolerated). Structured text is not
//! supported: use JSON for control flow. Expressions are the public watch AST;
//! reads see `/world`, `/let`, and `/fail` (reason/verb). No model or clock calls.
use crate::{
    Budget,
    watches::{Expr, Kernels},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 32 * 1024;
const MAX_CODE: usize = 256;
const MAX_DEPTH: usize = 16;
const MAX_COUNT: u32 = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid(String),
    Exhausted,
}
fn invalid(s: &str) -> Error {
    Error::Invalid(s.into())
}

/// Exact argument names/types; no unknown arguments, coercions or default grants.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ArgType {
    String,
    Integer,
    Boolean,
    Object,
    Array,
}
impl ArgType {
    fn accepts(&self, v: &Value) -> bool {
        match self {
            Self::String => v.is_string(),
            Self::Integer => v.is_i64() || v.is_u64(),
            Self::Boolean => v.is_boolean(),
            Self::Object => v.is_object(),
            Self::Array => v.is_array(),
        }
    }
}
#[derive(Debug, Clone)]
pub struct Verb {
    /// Thousandths in 0..=1000. Integer-only deterministic impact arithmetic.
    pub impact: u16,
    pub args: BTreeMap<String, ArgType>,
}
pub type Kit = BTreeMap<String, Verb>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub enum Join {
    #[default]
    IfOk,
    Always,
    IfFailed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
pub enum Node {
    Act {
        verb: String,
        #[serde(default)]
        args: BTreeMap<String, Expr>,
        #[serde(default)]
        then: Join,
        #[serde(default)]
        bind: Option<String>,
    },
    If {
        cond: Expr,
        body: Vec<Node>,
        #[serde(default)]
        otherwise: Vec<Node>,
    },
    Loop {
        times: u32,
        body: Vec<Node>,
    },
    When {
        cond: Expr,
        times: u32,
        #[serde(default)]
        rearm: u32,
        #[serde(default)]
        until: Option<Expr>,
        body: Vec<Node>,
    },
    Group {
        body: Vec<Node>,
    },
    /// First true branch only, in declaration order.
    Choose {
        branches: Vec<Branch>,
    },
    Let {
        name: String,
        value: Expr,
    },
    FinishGoal,
    DropGoal,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub cond: Expr,
    pub body: Vec<Node>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub body: Vec<Node>,
    #[serde(default)]
    pub until: Option<Expr>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Code {
    Act {
        verb: String,
        args: BTreeMap<String, Expr>,
        then: Join,
        bind: Option<String>,
        impact: u16,
    },
    Branch {
        cond: Expr,
        no: usize,
    },
    Jump(usize),
    Repeat {
        times: u32,
        end: usize,
    },
    When {
        cond: Expr,
        times: u32,
        rearm: u32,
        until: Option<Expr>,
        end: usize,
    },
    Let {
        name: String,
        value: Expr,
    },
    Finish,
    Drop,
}
/// Construct through `parse`/`compile`, not unchecked deserialization.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Program {
    code: Vec<Code>,
    until: Option<Expr>,
}
fn bounded(v: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(v).map_err(|_| invalid("encoding"))?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("byte limit"));
    }
    // Also enforces the integer-only watch/guest value profile.
    fn walk(v: &Value, d: usize) -> bool {
        d <= 64
            && match v {
                Value::Number(n) => n.is_i64() || n.is_u64(),
                Value::Array(a) => a.iter().all(|v| walk(v, d + 1)),
                Value::Object(m) => m.values().all(|v| walk(v, d + 1)),
                _ => true,
            }
    }
    if !walk(
        &serde_json::from_slice(&bytes).map_err(|_| invalid("value"))?,
        0,
    ) {
        return Err(invalid("value/depth limit"));
    }
    Ok(())
}
fn name(s: &str) -> Result<(), Error> {
    if s.is_empty() || s.len() > 64 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(invalid("binding name"));
    }
    Ok(())
}
impl Program {
    pub fn compile(source: Source, kit: &Kit) -> Result<Self, Error> {
        bounded(&source)?;
        let mut p = Self {
            code: vec![],
            until: source.until,
        };
        p.emit(&source.body, kit, 0)?;
        Ok(p)
    }
    fn emit(&mut self, nodes: &[Node], kit: &Kit, depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(invalid("program depth"));
        }
        for node in nodes {
            if self.code.len() >= MAX_CODE {
                return Err(invalid("instruction limit"));
            }
            match node {
                Node::Act {
                    verb,
                    args,
                    then,
                    bind,
                } => {
                    let spec = kit.get(verb).ok_or_else(|| invalid("unknown verb"))?;
                    if spec.impact > 1000
                        || args.len() != spec.args.len()
                        || args.keys().ne(spec.args.keys())
                    {
                        return Err(invalid("verb arguments/impact"));
                    }
                    for (key, e) in args {
                        if let Expr::Literal { value } = e
                            && !spec.args[key].accepts(value)
                        {
                            return Err(invalid("argument type"));
                        }
                    }
                    if let Some(n) = bind {
                        name(n)?;
                    }
                    self.code.push(Code::Act {
                        verb: verb.clone(),
                        args: args.clone(),
                        then: then.clone(),
                        bind: bind.clone(),
                        impact: spec.impact,
                    });
                }
                Node::If {
                    cond,
                    body,
                    otherwise,
                } => {
                    let start = self.code.len();
                    self.code.push(Code::Branch {
                        cond: cond.clone(),
                        no: 0,
                    });
                    self.emit(body, kit, depth + 1)?;
                    let jump = self.code.len();
                    self.code.push(Code::Jump(0));
                    let no = self.code.len();
                    self.emit(otherwise, kit, depth + 1)?;
                    self.code[start] = Code::Branch {
                        cond: cond.clone(),
                        no,
                    };
                    self.code[jump] = Code::Jump(self.code.len());
                }
                Node::Loop { times, body } | Node::When { times, body, .. } => {
                    if *times == 0 || *times > MAX_COUNT {
                        return Err(invalid("repeat count"));
                    }
                    let start = self.code.len();
                    self.code.push(Code::Jump(0));
                    self.emit(body, kit, depth + 1)?;
                    self.code.push(Code::Jump(start));
                    let end = self.code.len();
                    self.code[start] = match node {
                        Node::When {
                            cond, rearm, until, ..
                        } => {
                            if *rearm > MAX_COUNT {
                                return Err(invalid("rearm count"));
                            }
                            Code::When {
                                cond: cond.clone(),
                                times: *times,
                                rearm: *rearm,
                                until: until.clone(),
                                end,
                            }
                        }
                        _ => Code::Repeat { times: *times, end },
                    };
                }
                Node::Group { body } => self.emit(body, kit, depth + 1)?,
                Node::Choose { branches } => {
                    let mut jumps = vec![];
                    for branch in branches {
                        let start = self.code.len();
                        self.code.push(Code::Jump(0));
                        self.emit(&branch.body, kit, depth + 1)?;
                        jumps.push(self.code.len());
                        self.code.push(Code::Jump(0));
                        self.code[start] = Code::Branch {
                            cond: branch.cond.clone(),
                            no: self.code.len(),
                        };
                    }
                    for j in jumps {
                        self.code[j] = Code::Jump(self.code.len());
                    }
                }
                Node::Let { name: n, value } => {
                    name(n)?;
                    self.code.push(Code::Let {
                        name: n.clone(),
                        value: value.clone(),
                    });
                }
                Node::FinishGoal => self.code.push(Code::Finish),
                Node::DropGoal => self.code.push(Code::Drop),
            }
            if self.code.len() > MAX_CODE {
                return Err(invalid("instruction limit"));
            }
        }
        Ok(())
    }
    pub fn parse(text: &str, kit: &Kit) -> Result<Self, Error> {
        if text.len() > MAX_BYTES {
            return Err(invalid("byte limit"));
        }
        let text = text.rsplit("</think>").next().unwrap_or(text).trim();
        if text.starts_with('{') {
            return Self::compile(
                serde_json::from_str(text).map_err(|_| invalid("JSON program"))?,
                kit,
            );
        }
        // Small call-text subset; no control-flow guesses or executable source.
        let mut rest = text;
        let mut body = vec![];
        while !rest
            .trim_matches(|c: char| c.is_whitespace() || ",;)".contains(c))
            .is_empty()
        {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ",;)".contains(c));
            let open = rest.find('(').ok_or_else(|| invalid("call expected"))?;
            let verb = rest[..open].trim().to_string();
            rest = &rest[open + 1..];
            let mut quoted = false;
            let mut escape = false;
            let mut nesting = 0i32;
            let mut end = rest.len();
            for (i, c) in rest.char_indices() {
                if escape {
                    escape = false;
                    continue;
                }
                if quoted && c == '\\' {
                    escape = true;
                    continue;
                }
                if c == '"' {
                    quoted = !quoted;
                }
                if quoted {
                    continue;
                }
                match c {
                    '{' | '[' => nesting += 1,
                    '}' | ']' => nesting -= 1,
                    ')' if nesting == 0 => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            let raw = rest[..end].trim().trim_end_matches(',').trim();
            let values: BTreeMap<String, Value> = if raw.is_empty() {
                BTreeMap::new()
            } else if raw.starts_with('{') {
                serde_json::from_str(raw).map_err(|_| invalid("call arguments"))?
            } else {
                let spec = kit.get(&verb).ok_or_else(|| invalid("unknown verb"))?;
                if spec.args.len() != 1 {
                    return Err(invalid("single argument"));
                }
                let value = serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
                BTreeMap::from([(spec.args.keys().next().unwrap().clone(), value)])
            };
            body.push(Node::Act {
                verb,
                args: values
                    .into_iter()
                    .map(|(k, v)| (k, Expr::Literal { value: v }))
                    .collect(),
                then: Join::IfOk,
                bind: None,
            });
            if body.len() > MAX_CODE {
                return Err(invalid("instruction limit"));
            }
            rest = &rest[end..];
        }
        Self::compile(Source { body, until: None }, kit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Running,
    Completed,
    Reached,
    Dropped,
    Stopped,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Counter {
    count: u32,
    false_ticks: u32,
    armed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    id: u64,
    verb: String,
    bind: Option<String>,
    impact: u16,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub reason: String,
    pub verb: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Machine {
    program: Program,
    pc: usize,
    counters: BTreeMap<usize, Counter>,
    bindings: BTreeMap<String, Value>,
    failure: Option<Failure>,
    ok: bool,
    pending: Option<Pending>,
    /// Previous recorded tick environment for watches::Expr::Changed.
    previous: Option<Value>,
    queued: Option<Program>,
    next_id: u64,
    pub status: Status,
    /// Impact of dispatched actions, including failed actions, in thousandths.
    pub ran_impact: u16,
}
#[derive(Debug, Clone)]
pub enum Input {
    Tick,
    Outcome {
        id: u64,
        result: Result<Value, String>,
    },
    Arrive(Program),
    Stop,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    Act {
        id: u64,
        verb: String,
        args: Map<String, Value>,
    },
    /// Controller must stop/cancel this request; no claim of remote cancellation.
    Cancel { id: u64 },
}
fn combine(a: u16, b: u16) -> u16 {
    // Round impact upward, so rounding cannot accidentally open the gate.
    1000 - (((1000 - a) as u32 * (1000 - b) as u32) / 1000) as u16
}
impl Machine {
    pub fn new(program: Program) -> Self {
        Self {
            program,
            pc: 0,
            counters: BTreeMap::new(),
            bindings: BTreeMap::new(),
            failure: None,
            ok: true,
            pending: None,
            previous: None,
            queued: None,
            next_id: 0,
            status: Status::Running,
            ran_impact: 0,
        }
    }
    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }
    pub fn binding(&self, name: &str) -> Option<&Value> {
        self.bindings.get(name)
    }
    /// Remaining reachable suffix, conservatively including both conditional arms.
    /// Active loop bodies are included once, not once per remaining iteration.
    pub fn remaining_impact(&self) -> u16 {
        let start = self
            .counters
            .keys()
            .filter(|p| **p <= self.pc)
            .min()
            .copied()
            .unwrap_or(self.pc);
        self.program.code.iter().skip(start).fold(
            // pc advanced past the pending instruction. A loop scan already
            // includes that instruction, so include it separately only outside.
            self.pending
                .as_ref()
                .filter(|_| start == self.pc)
                .map_or(0, |p| p.impact),
            |a, c| match c {
                Code::Act { impact, .. } => combine(a, *impact),
                _ => a,
            },
        )
    }
    fn replace(&mut self, p: Program) {
        let failure = self.failure.take();
        let next_id = self.next_id;
        *self = Self::new(p);
        self.failure = failure;
        self.next_id = next_id;
    }
    /// Transactional on errors/exhaustion. `Stop` bypasses all budgets and gates.
    /// `world` is recorded product state, never a model's assertion of success.
    /// Only Tick dispatches an action; outcomes and arrivals never execute a verb.
    pub fn apply(
        &mut self,
        input: Input,
        world: &Value,
        kit: &Kit,
        threshold: u16,
        kernels: &impl Kernels,
        budget: &mut Budget,
    ) -> Result<Vec<Effect>, Error> {
        if matches!(input, Input::Stop) {
            let out = self
                .pending
                .take()
                .map(|p| Effect::Cancel { id: p.id })
                .into_iter()
                .collect();
            self.queued = None;
            self.status = Status::Stopped;
            return Ok(out);
        }
        if threshold > 1000 {
            return Err(invalid("threshold"));
        }
        budget.charge(1).map_err(|_| Error::Exhausted)?;
        bounded(self)?;
        bounded(world)?;
        budget
            .charge(
                serde_json::to_vec(self)
                    .map_err(|_| invalid("state"))?
                    .len() as u64
                    + serde_json::to_vec(world)
                        .map_err(|_| invalid("world"))?
                        .len() as u64,
            )
            .map_err(|_| Error::Exhausted)?;
        let mut next = self.clone();
        let tick = matches!(input, Input::Tick);
        let effects = next.advance(input, world, kit, threshold, kernels, budget)?;
        if tick {
            next.previous = Some(next.env(world));
        }
        bounded(&next)?;
        *self = next;
        Ok(effects)
    }
    fn env(&self, world: &Value) -> Value {
        json!({"world":world,"let":self.bindings,"fail":self.failure})
    }
    fn eval(
        &self,
        e: &Expr,
        world: &Value,
        k: &impl Kernels,
        b: &mut Budget,
    ) -> Result<Value, Error> {
        e.evaluate(&self.env(world), self.previous.as_ref(), k, b)
            .map_err(|e| match e {
                crate::watches::EvalError::Exhausted => Error::Exhausted,
                _ => invalid("expression"),
            })
    }
    fn test(&self, e: &Expr, w: &Value, k: &impl Kernels, b: &mut Budget) -> Result<bool, Error> {
        self.eval(e, w, k, b)?
            .as_bool()
            .ok_or_else(|| invalid("condition must be boolean"))
    }
    fn advance(
        &mut self,
        input: Input,
        world: &Value,
        kit: &Kit,
        threshold: u16,
        k: &impl Kernels,
        b: &mut Budget,
    ) -> Result<Vec<Effect>, Error> {
        match input {
            Input::Arrive(p) => {
                if self.status == Status::Stopped {
                    return Ok(vec![]);
                }
                if self.pending.is_some() && self.remaining_impact() >= threshold {
                    self.queued = Some(p);
                    return Ok(vec![]);
                }
                let out = self
                    .pending
                    .take()
                    .map(|p| Effect::Cancel { id: p.id })
                    .into_iter()
                    .collect();
                self.replace(p);
                return Ok(out);
            }
            Input::Outcome { id, result } => {
                if self.pending.as_ref().is_none_or(|p| p.id != id) {
                    return Ok(vec![]);
                }
                let p = self.pending.take().unwrap();
                self.ok = result.is_ok();
                match result {
                    Ok(v) => {
                        bounded(&v)?;
                        if let Some(n) = p.bind {
                            self.bindings.insert(n, v);
                        }
                    }
                    Err(reason) => {
                        self.failure = Some(Failure {
                            reason,
                            verb: p.verb,
                        });
                    }
                }
                if let Some(p) = self.queued.take() {
                    self.replace(p);
                }
                return Ok(vec![]);
            }
            Input::Stop => unreachable!(),
            Input::Tick => {}
        }
        if self.status != Status::Running {
            return Ok(vec![]);
        }
        if let Some(e) = &self.program.until
            && self.test(e, world, k, b)?
        {
            self.status = Status::Reached;
            self.queued = None;
            return Ok(self
                .pending
                .take()
                .map(|p| Effect::Cancel { id: p.id })
                .into_iter()
                .collect());
        }
        if self.pending.is_some() {
            return Ok(vec![]);
        }
        // Every internal instruction charges fuel; even an empty repeating body is bounded.
        while let Some(code) = self.program.code.get(self.pc).cloned() {
            b.charge(1).map_err(|_| Error::Exhausted)?;
            match code {
                Code::Act {
                    verb,
                    args,
                    then,
                    bind,
                    impact,
                } => {
                    self.pc += 1;
                    if !match then {
                        Join::Always => true,
                        Join::IfOk => self.ok,
                        Join::IfFailed => !self.ok,
                    } {
                        continue;
                    }
                    let spec = kit.get(&verb).ok_or_else(|| invalid("unknown verb"))?;
                    let mut values = Map::new();
                    for (n, e) in args {
                        values.insert(n, self.eval(&e, world, k, b)?);
                    }
                    if spec.impact != impact
                        || values.len() != spec.args.len()
                        || spec
                            .args
                            .iter()
                            .any(|(n, t)| values.get(n).is_none_or(|v| !t.accepts(v)))
                    {
                        return Err(invalid("runtime arguments/kit changed"));
                    }
                    let id = self.next_id;
                    self.next_id = id
                        .checked_add(1)
                        .ok_or_else(|| invalid("action id exhausted"))?;
                    self.pending = Some(Pending {
                        id,
                        verb: verb.clone(),
                        bind,
                        impact,
                    });
                    self.ran_impact = combine(self.ran_impact, impact);
                    return Ok(vec![Effect::Act {
                        id,
                        verb,
                        args: values,
                    }]);
                }
                Code::Branch { cond, no } => {
                    self.pc = if self.test(&cond, world, k, b)? {
                        self.pc + 1
                    } else {
                        no
                    };
                }
                Code::Jump(to) => self.pc = to,
                Code::Repeat { times, end } => {
                    let c = self.counters.entry(self.pc).or_insert(Counter {
                        count: 0,
                        false_ticks: 0,
                        armed: true,
                    });
                    if c.count == times {
                        self.counters.remove(&self.pc);
                        self.pc = end;
                    } else {
                        c.count += 1;
                        self.pc += 1;
                    }
                }
                Code::When {
                    cond,
                    times,
                    rearm,
                    until,
                    end,
                } => {
                    let done = until
                        .as_ref()
                        .map(|e| self.test(e, world, k, b))
                        .transpose()?
                        .unwrap_or(false);
                    if done
                        || self
                            .counters
                            .get(&self.pc)
                            .is_some_and(|c| c.count == times)
                    {
                        self.counters.remove(&self.pc);
                        self.pc = end;
                        continue;
                    }
                    let yes = self.test(&cond, world, k, b)?;
                    let c = self.counters.entry(self.pc).or_insert(Counter {
                        count: 0,
                        false_ticks: 0,
                        armed: true,
                    });
                    if !yes {
                        c.false_ticks = c.false_ticks.saturating_add(1);
                        if c.false_ticks >= rearm {
                            c.armed = true;
                        }
                        return Ok(vec![]);
                    }
                    c.false_ticks = 0;
                    if !c.armed {
                        return Ok(vec![]);
                    }
                    c.count += 1;
                    c.armed = rearm == 0;
                    self.pc += 1;
                }
                Code::Let { name, value } => {
                    let v = self.eval(&value, world, k, b)?;
                    self.bindings.insert(name, v);
                    self.pc += 1;
                }
                Code::Finish => {
                    self.pc += 1;
                    if self.program.until.is_some() {
                        self.ok = false;
                        self.failure = Some(Failure {
                            verb: "finish_goal".into(),
                            reason: "until goals require world evidence".into(),
                        });
                    } else {
                        self.status = Status::Reached;
                        return Ok(vec![]);
                    }
                }
                Code::Drop => {
                    self.status = Status::Dropped;
                    return Ok(vec![]);
                }
            }
        }
        // Exhausting a program with an until goal leaves it observing, not reached.
        if self.program.until.is_none() {
            self.status = Status::Completed;
        }
        Ok(vec![])
    }
}
