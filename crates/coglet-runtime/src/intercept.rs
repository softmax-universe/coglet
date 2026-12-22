//! Ordered, fail-closed intercept pipeline for the Router/Adapter boundary.
//!
//! Policy that must not live in guest coglets (spend budgets, adapter
//! allowlists, ...) is expressed as [`Interceptor`]s evaluated *outside* the
//! guest, before a `llm.complete`, `adapter.act` or `manage.patch` is
//! dispatched. Guest Wasm and the ABI are untouched.
//!
//! Required invariants:
//! - Interceptors run in registration order; the first non-allow outcome wins.
//! - Fail closed: an interceptor error, panic or overrun of the per-interceptor
//!   time limit is a denial, never a pass.
//! - Every decision is submitted to the [`TraceSink`] before returning; a sink
//!   failure cannot turn a denial into an allow.
//!   An allow is only returned if its record was durably accepted by the sink.
//! - Interceptors observe a call with `check` (no mutation); state such as spend
//!   is charged by `commit`, which runs only once every interceptor has allowed.
//!   A call denied by a later interceptor therefore never consumes budget. If
//!   the allow record cannot be written the call is denied but the charge is
//!   kept, which errs on the side of spending less.
//!
//! Timeouts are cooperative and deterministic: the pipeline measures each
//! `check` against an injectable [`Clock`] and long-running interceptors should
//! poll [`Deadline::expired`]. A synchronous call cannot be pre-empted here, so
//! an overrun is detected when the interceptor returns.
//!
//! Rollout modes: an interceptor registered with [`Pipeline::push_with_mode`]
//! as [`InterceptMode::Observe`] is evaluated like any other, but its refusal
//! (verdict, error, panic or overrun) is recorded as an `intercept.observed`
//! `would_deny` record and the call proceeds. Registering the same interceptor
//! as [`InterceptMode::Enforce`] makes the same refusal block the same call.
//! Observe relaxes only that interceptor's own judgment: it never relaxes
//! another interceptor, never skips the audit sink (a sink failure still
//! denies), never mutates the payload, and is refused for interceptors that do
//! not declare [`Interceptor::observable`] (static grants such as the adapter
//! allowlist cannot be observed). An observed refusal charges no `commit` state.
//!
//! Payloads are never stored in the trace, only their SHA-256 digest.
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// Longest interceptor-supplied text kept in a trace record.
const MAX_REASON: usize = 200;

/// The boundaries covered by the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Boundary {
    #[serde(rename = "llm.complete")]
    LlmComplete,
    #[serde(rename = "llm.chat")]
    LlmChat,
    #[serde(rename = "adapter.act")]
    AdapterAct,
    #[serde(rename = "manage.patch")]
    ManagePatch,
}

impl Boundary {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LlmComplete => "llm.complete",
            Self::LlmChat => "llm.chat",
            Self::AdapterAct => "adapter.act",
            Self::ManagePatch => "manage.patch",
        }
    }
}

/// A request about to cross the boundary. Carries only what policy needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub coglet: String,
    pub boundary: Boundary,
    /// Model (`llm.complete`), adapter id (`adapter.act`) or patch target.
    pub target: String,
    /// Action name; present for `adapter.act` only.
    pub action: Option<String>,
    /// Requested spend in the coglet's budget unit (for example tokens).
    pub units: u64,
    pub payload_sha256: String,
}

fn digest(payload: &Value) -> String {
    // serde_json's default map is ordered, so the encoding is deterministic.
    let bytes = serde_json::to_vec(payload).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}

impl Call {
    pub fn llm_complete(coglet: &str, model: &str, units: u64, payload: &Value) -> Self {
        Self::new(coglet, Boundary::LlmComplete, model, None, units, payload)
    }
    pub fn llm_chat(coglet: &str, model: &str, units: u64, payload: &Value) -> Self {
        Self::new(coglet, Boundary::LlmChat, model, None, units, payload)
    }
    pub fn adapter_act(coglet: &str, adapter: &str, action: &str, payload: &Value) -> Self {
        Self::new(
            coglet,
            Boundary::AdapterAct,
            adapter,
            Some(action),
            0,
            payload,
        )
    }
    pub fn manage_patch(coglet: &str, target: &str, payload: &Value) -> Self {
        Self::new(coglet, Boundary::ManagePatch, target, None, 0, payload)
    }
    fn new(
        coglet: &str,
        boundary: Boundary,
        target: &str,
        action: Option<&str>,
        units: u64,
        payload: &Value,
    ) -> Self {
        Self {
            coglet: coglet.into(),
            boundary,
            target: target.into(),
            action: action.map(Into::into),
            units,
            payload_sha256: digest(payload),
        }
    }
}

/// Monotonic millisecond clock, injectable so tests need no real time.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Wall-clock implementation backed by `Instant`.
pub struct SystemClock(std::time::Instant);
impl SystemClock {
    pub fn new() -> Self {
        Self(std::time::Instant::now())
    }
}
impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Handed to `check` so long interceptors can stop early.
pub struct Deadline {
    clock: Arc<dyn Clock>,
    started: u64,
    limit_ms: u64,
}
impl Deadline {
    pub fn expired(&self) -> bool {
        self.clock.now_ms().saturating_sub(self.started) > self.limit_ms
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(String),
}

pub trait Interceptor: Send {
    /// Unique, stable name recorded in the trace.
    fn name(&self) -> &str;
    /// Boundaries this interceptor evaluates; others skip it.
    fn applies(&self, boundary: Boundary) -> bool;
    /// Judge a call without side effects. `Err` and panics deny.
    fn check(&self, call: &Call, deadline: &Deadline) -> Result<Verdict, String>;
    /// Charge state for a call every interceptor allowed. Default: nothing.
    fn commit(&mut self, _call: &Call) {}
    /// Whether a refusal from this interceptor may be rolled out in observe
    /// mode. Defaults to `false`: static capability boundaries must stay
    /// enforced, so an interceptor opts in explicitly.
    fn observable(&self) -> bool {
        false
    }
}

/// Per-interceptor rollout mode, fixed at registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InterceptMode {
    /// A refusal is audited as `would_deny` and the call proceeds.
    Observe,
    /// A refusal blocks the call (the default for [`Pipeline::push`]).
    Enforce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyKind {
    /// The interceptor returned `Verdict::Deny`.
    Policy,
    /// The interceptor returned `Err`.
    Error,
    Panic,
    Timeout,
    /// The trace sink refused the allow record.
    Audit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denial {
    pub interceptor: String,
    pub index: usize,
    pub kind: DenyKind,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(Denial),
}
impl Decision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// One auditable decision. Serialises to the trace as `intercept.decision`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TraceRecord {
    pub kind: &'static str,
    pub seq: u64,
    pub coglet: String,
    pub boundary: Boundary,
    pub target: String,
    pub action: Option<String>,
    pub units: u64,
    pub payload_sha256: String,
    pub outcome: &'static str,
    pub interceptor: Option<String>,
    pub index: Option<usize>,
    pub deny_kind: Option<DenyKind>,
    pub reason: Option<String>,
}
impl TraceRecord {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Destination for decisions. `Err` means the record was not kept.
pub trait TraceSink {
    fn record(&mut self, record: TraceRecord) -> Result<(), String>;
}

/// Bounded in-memory sink. Never drops old records: when full it refuses new
/// ones, which makes the pipeline deny rather than lose audit history.
pub struct MemoryTrace {
    cap: usize,
    records: Vec<TraceRecord>,
}
impl MemoryTrace {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            records: Vec::new(),
        }
    }
    pub fn records(&self) -> &[TraceRecord] {
        &self.records
    }
}
impl TraceSink for MemoryTrace {
    fn record(&mut self, record: TraceRecord) -> Result<(), String> {
        if self.records.len() >= self.cap {
            return Err("trace full".into());
        }
        self.records.push(record);
        Ok(())
    }
}

/// Ordered interceptor chain plus its audit sink.
pub struct Pipeline<S: TraceSink = MemoryTrace> {
    interceptors: Vec<(String, InterceptMode, Box<dyn Interceptor>)>,
    sink: S,
    clock: Arc<dyn Clock>,
    timeout_ms: u64,
    seq: u64,
}

impl Pipeline<MemoryTrace> {
    /// Real clock, 1024-record in-memory trace.
    pub fn new(timeout_ms: u64) -> Self {
        Self::with_parts(
            MemoryTrace::new(1024),
            Arc::new(SystemClock::new()),
            timeout_ms,
        )
    }
}

impl<S: TraceSink> Pipeline<S> {
    pub fn with_parts(sink: S, clock: Arc<dyn Clock>, timeout_ms: u64) -> Self {
        Self {
            interceptors: Vec::new(),
            sink,
            clock,
            timeout_ms,
            seq: 0,
        }
    }

    /// Append an interceptor in [`InterceptMode::Enforce`]; order of calls is
    /// evaluation order.
    pub fn push(&mut self, interceptor: impl Interceptor + 'static) -> Result<(), String> {
        self.push_with_mode(interceptor, InterceptMode::Enforce)
    }

    /// Append an interceptor with an explicit rollout mode. Observe is refused
    /// unless the interceptor declares itself [`Interceptor::observable`].
    pub fn push_with_mode(
        &mut self,
        interceptor: impl Interceptor + 'static,
        mode: InterceptMode,
    ) -> Result<(), String> {
        let name = catch_unwind(AssertUnwindSafe(|| interceptor.name().to_string()))
            .map_err(|_| "interceptor name panicked".to_string())?;
        if name.is_empty() || self.interceptors.iter().any(|(n, ..)| *n == name) {
            return Err(format!("interceptor name empty or duplicate: {name:?}"));
        }
        if mode == InterceptMode::Observe
            && !catch_unwind(AssertUnwindSafe(|| interceptor.observable())).unwrap_or(false)
        {
            return Err(format!("interceptor {name:?} cannot run in observe mode"));
        }
        self.interceptors.push((name, mode, Box::new(interceptor)));
        Ok(())
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// Decide a call. Interceptor callbacks are panic-contained; decisions are
    /// submitted to the sink before returning (a failed sink cannot retain them).
    pub fn evaluate(&mut self, call: &Call) -> Decision {
        let mut failure = None;
        let mut applicable = Vec::new();
        let mut observed = Vec::new();
        for (index, (name, mode, ic)) in self.interceptors.iter().enumerate() {
            let started = self.clock.now_ms();
            let deadline = Deadline {
                clock: self.clock.clone(),
                started,
                limit_ms: self.timeout_ms,
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                if ic.applies(call.boundary) {
                    ic.check(call, &deadline).map(Some)
                } else {
                    Ok(None)
                }
            }));
            let overran = self.clock.now_ms().saturating_sub(started) > self.timeout_ms;
            let (kind, reason) = match outcome {
                Err(_) => (DenyKind::Panic, "interceptor panicked".to_string()),
                Ok(Err(e)) => (DenyKind::Error, e),
                Ok(Ok(Some(Verdict::Deny(r)))) => (DenyKind::Policy, r),
                Ok(_) if overran => (DenyKind::Timeout, "interceptor exceeded time limit".into()),
                Ok(Ok(Some(Verdict::Allow))) => {
                    applicable.push(index);
                    continue;
                }
                Ok(Ok(None)) => continue,
            };
            let denial = (index, name.clone(), kind, reason);
            if *mode == InterceptMode::Observe {
                observed.push(denial);
                continue;
            }
            failure = Some(denial);
            break;
        }
        if failure.is_none() {
            // Commit phase: only reached when everyone allowed.
            for index in applicable {
                let (name, mode, ic) = &mut self.interceptors[index];
                if catch_unwind(AssertUnwindSafe(|| ic.commit(call))).is_err() {
                    let reason = "interceptor panicked while committing".to_string();
                    let denial = (index, name.clone(), DenyKind::Panic, reason);
                    if *mode == InterceptMode::Observe {
                        observed.push(denial);
                        continue;
                    }
                    failure = Some(denial);
                    break;
                }
            }
        }
        // Observed refusals are audited before the decision record. If one
        // cannot be recorded the call is denied: observe never turns a failed
        // audit into a silent pass.
        let mut observed_audit = None;
        for (index, interceptor, kind, reason) in observed {
            let denial = Denial {
                interceptor,
                index,
                kind,
                reason: truncate(&reason),
            };
            if let Err(e) = self.trace_with(call, Some(&denial), "intercept.observed", "would_deny")
            {
                observed_audit = Some(e);
                break;
            }
        }
        if let (None, Some(e)) = (&failure, observed_audit) {
            let index = self.interceptors.len();
            failure = Some((index, "pipeline".to_string(), DenyKind::Audit, e));
        }
        match failure {
            Some((index, interceptor, kind, reason)) => {
                let denial = Denial {
                    interceptor,
                    index,
                    kind,
                    reason: truncate(&reason),
                };
                // A deny stands even if the sink also fails.
                let _ = self.trace(call, Some(&denial));
                Decision::Deny(denial)
            }
            None => match self.trace(call, None) {
                Ok(()) => Decision::Allow,
                Err(e) => Decision::Deny(Denial {
                    interceptor: "pipeline".into(),
                    index: self.interceptors.len(),
                    kind: DenyKind::Audit,
                    reason: truncate(&e),
                }),
            },
        }
    }

    fn trace(&mut self, call: &Call, denial: Option<&Denial>) -> Result<(), String> {
        let outcome = if denial.is_some() { "deny" } else { "allow" };
        self.trace_with(call, denial, "intercept.decision", outcome)
    }

    fn trace_with(
        &mut self,
        call: &Call,
        denial: Option<&Denial>,
        kind: &'static str,
        outcome: &'static str,
    ) -> Result<(), String> {
        let seq = self.seq;
        self.seq = self.seq.saturating_add(1);
        self.sink.record(TraceRecord {
            kind,
            seq,
            coglet: call.coglet.clone(),
            boundary: call.boundary,
            target: call.target.clone(),
            action: call.action.clone(),
            units: call.units,
            payload_sha256: call.payload_sha256.clone(),
            outcome,
            interceptor: denial.map(|d| d.interceptor.clone()),
            index: denial.map(|d| d.index),
            deny_kind: denial.map(|d| d.kind),
            reason: denial.map(|d| d.reason.clone()),
        })
    }
}

fn truncate(text: &str) -> String {
    text.chars().take(MAX_REASON).collect()
}

/// Reference interceptor: per-coglet `llm.complete` spend ceiling. A coglet
/// without a configured limit is denied, including zero-unit requests.
pub struct BudgetInterceptor {
    limits: BTreeMap<String, u64>,
    spent: BTreeMap<String, u64>,
}
impl BudgetInterceptor {
    pub const NAME: &'static str = "budget";
    pub fn new(limits: impl IntoIterator<Item = (String, u64)>) -> Self {
        Self {
            limits: limits.into_iter().collect(),
            spent: BTreeMap::new(),
        }
    }
    pub fn spent(&self, coglet: &str) -> u64 {
        self.spent.get(coglet).copied().unwrap_or(0)
    }
}
impl Interceptor for BudgetInterceptor {
    fn name(&self) -> &str {
        Self::NAME
    }
    fn applies(&self, boundary: Boundary) -> bool {
        matches!(boundary, Boundary::LlmComplete | Boundary::LlmChat)
    }
    fn check(&self, call: &Call, _: &Deadline) -> Result<Verdict, String> {
        let Some(&limit) = self.limits.get(&call.coglet) else {
            return Ok(Verdict::Deny("no budget configured".into()));
        };
        // Overflow means the request cannot possibly fit.
        match self.spent(&call.coglet).checked_add(call.units) {
            Some(total) if total <= limit => Ok(Verdict::Allow),
            _ => Ok(Verdict::Deny(format!(
                "budget exceeded: limit {limit}, spent {}, requested {}",
                self.spent(&call.coglet),
                call.units
            ))),
        }
    }
    fn observable(&self) -> bool {
        true
    }
    fn commit(&mut self, call: &Call) {
        let spent = self.spent.entry(call.coglet.clone()).or_insert(0);
        *spent = spent.saturating_add(call.units);
    }
}

/// Which actions of one adapter a coglet may invoke.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actions {
    Any,
    Only(BTreeSet<String>),
}

/// Reference interceptor: `adapter.act` allowlist keyed by coglet then adapter.
/// Anything not listed is denied. It is a static capability boundary and is not
/// `observable`, so it cannot be registered in observe mode.
pub struct AllowlistInterceptor {
    rules: BTreeMap<(String, String), Actions>,
}
impl AllowlistInterceptor {
    pub const NAME: &'static str = "adapter_allowlist";
    pub fn new(rules: impl IntoIterator<Item = (String, String, Actions)>) -> Self {
        Self {
            rules: rules.into_iter().map(|(c, a, x)| ((c, a), x)).collect(),
        }
    }
}
impl Interceptor for AllowlistInterceptor {
    fn name(&self) -> &str {
        Self::NAME
    }
    fn applies(&self, boundary: Boundary) -> bool {
        boundary == Boundary::AdapterAct
    }
    fn check(&self, call: &Call, _: &Deadline) -> Result<Verdict, String> {
        let action = call.action.as_deref().unwrap_or_default();
        let allowed = match self.rules.get(&(call.coglet.clone(), call.target.clone())) {
            Some(Actions::Any) => true,
            Some(Actions::Only(set)) => set.contains(action),
            None => false,
        };
        Ok(if allowed {
            Verdict::Allow
        } else {
            Verdict::Deny(format!("adapter.act not allowed: {}/{action}", call.target))
        })
    }
}
