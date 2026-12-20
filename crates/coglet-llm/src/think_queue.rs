//! Bounded priority think scheduling with per-route batch waves (idea #381).
//!
//! Host-side policy only. Guests emit a score and a short `why`; they never read a
//! clock. The scheduler owns no threads, timers or sleeps: the host injects a
//! monotonic millisecond clock into every call, asks [`ThinkQueue::next_wake`] when
//! to poll next, and reports [`ThinkQueue::complete`] / [`ThinkQueue::cancel`]
//! explicitly. It ranks inside existing `llm.*` grants and budgets and never
//! replaces them; it also does not build prompts (see `sdk/fast-loop/src/prompt.rs`
//! for the stable prefix layout).
//!
//! Rules:
//! * Effective score = request score x recency factor. The factor is
//!   `recency_floor` right after the coglet's last completed think and rises
//!   linearly to 1 over half the rethink interval, so a coglet that just thought
//!   yields to an equal-score one that did not.
//! * An effective score below `epsilon` at submission is dropped, never queued.
//! * Order: effective score (high first), then `rank` (low first), then arrival
//!   order, then coglet id. Fully deterministic.
//! * A route has `max_parallel` slots. While some slot is still decoding, a new
//!   prefill would stall it, so waiting thinks start together (one wave) only once
//!   the route is idle or `batch_wait_ms` has elapsed since a slot freed with work
//!   waiting.
//! * Every failure leaves the scheduler state unchanged (fail closed).
//!   A coglet holds at most one queue entry or slot; completion and cancellation
//!   release it exactly once.
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

/// Hard ceilings so a bad config cannot build an unbounded scheduler.
pub const MAX_QUEUE: usize = 65_536;
pub const MAX_PARALLEL: usize = 1_024;
pub const MAX_ROUTES: usize = 256;
pub const MAX_ID_BYTES: usize = 256;
pub const MAX_WHY_BYTES: usize = 64;

/// Recency floor from the idea: 0.51 right after the last think.
pub const DEFAULT_RECENCY_FLOOR: f64 = 0.51;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Max waiting requests across all routes.
    pub max_queue: usize,
    /// Slots per model route. Only listed routes are accepted.
    pub routes: BTreeMap<String, usize>,
    /// How long a freed slot waits for company before a mid-decode wave starts.
    pub batch_wait_ms: u64,
    /// Effective scores below this are dropped. Finite, in `[0, 1]`.
    pub epsilon: f64,
    /// Time for recency to recover is half of this. Must be > 0.
    pub rethink_interval_ms: u64,
    /// Recency factor right after a think. Finite, in `[0, 1]`.
    pub recency_floor: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub coglet: String,
    pub route: String,
    /// Guest-supplied urgency, finite, in `[0, 1]`.
    pub score: f64,
    /// Tie break between equal effective scores; lower goes first.
    pub rank: u64,
    /// Short reason that travels into the journal.
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartReason {
    /// The route had no running think.
    Idle,
    /// The route was mid-decode and `batch_wait_ms` elapsed.
    BatchWait,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub ticket: Ticket,
    pub coglet: String,
    pub route: String,
    pub score: f64,
    pub effective_score: f64,
    pub why: String,
    pub reason: StartReason,
    pub waited_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Admission {
    Queued {
        effective_score: f64,
    },
    /// Effective score was below epsilon; nothing was queued.
    DroppedBelowEpsilon {
        effective_score: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancelled {
    Queued,
    /// A running think was cancelled and its slot released.
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThinkError {
    InvalidConfig(&'static str),
    InvalidRequest(&'static str),
    UnknownRoute,
    /// The coglet already has a queued or running think.
    Duplicate,
    QueueFull,
    /// Unknown, stale or already released ticket / coglet.
    NotFound,
    /// The injected clock went backwards.
    ClockRegressed,
}

impl fmt::Display for ThinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(m) => write!(f, "invalid think config: {m}"),
            Self::InvalidRequest(m) => write!(f, "invalid think request: {m}"),
            Self::UnknownRoute => f.write_str("unknown think route"),
            Self::Duplicate => f.write_str("coglet already has a queued or running think"),
            Self::QueueFull => f.write_str("think queue full"),
            Self::NotFound => f.write_str("no such think"),
            Self::ClockRegressed => f.write_str("think clock went backwards"),
        }
    }
}
impl std::error::Error for ThinkError {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub submitted: u64,
    pub dropped_below_epsilon: u64,
    pub started: u64,
    pub completed: u64,
    pub cancelled: u64,
    pub queued: usize,
    pub running: usize,
}

/// Telemetry retains the first 128 distinct `(route, why)` pairs seen after
/// opt-in. New pairs at capacity are ignored (counted in `dropped_keys`), never
/// evicting an existing pair or merging unrelated reasons into a quantile.
pub const MAX_WAIT_KEYS: usize = 128;
/// Each retained pair keeps only its most recent 256 starts, in poll order.
pub const MAX_WAIT_SAMPLES: usize = 256;

/// Queue-wait snapshot for one route and guest-supplied `why` (not StartReason).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitQuantiles {
    pub route: String,
    pub why: String,
    /// Number of retained samples, not the lifetime count of starts.
    pub samples: usize,
    pub p50_ms: u64,
    pub p99_ms: u64,
}

/// Bounded, observational telemetry fed exclusively by emitted [`Start`] records.
/// No samples/keys are allocated until enabled via [`ThinkQueue::with_wait_telemetry`].
/// Route and why bytes are bounded by queue admission's MAX_ID_BYTES/MAX_WHY_BYTES.
/// Counters saturate; `dropped_keys` counts starts for unretained pairs (including
/// repeated pairs), and `evicted_samples` counts oldest samples replaced.
#[derive(Debug, Default)]
pub struct WaitTelemetry {
    samples: BTreeMap<(String, String), VecDeque<u64>>,
    dropped_keys: u64,
    evicted_samples: u64,
}

impl WaitTelemetry {
    fn observe(&mut self, start: &Start) {
        // Look up by borrowed strings before cloning, including on overflow.
        let existing = self
            .samples
            .iter_mut()
            .find(|((route, why), _)| route == &start.route && why == &start.why);
        let samples = if let Some((_, samples)) = existing {
            samples
        } else {
            if self.samples.len() == MAX_WAIT_KEYS {
                self.dropped_keys = self.dropped_keys.saturating_add(1);
                return;
            }
            self.samples
                .entry((start.route.clone(), start.why.clone()))
                .or_default()
        };
        if samples.len() == MAX_WAIT_SAMPLES {
            samples.pop_front();
            self.evicted_samples = self.evicted_samples.saturating_add(1);
        }
        samples.push_back(start.waited_ms);
    }

    pub fn dropped_keys(&self) -> u64 {
        self.dropped_keys
    }

    pub fn evicted_samples(&self) -> u64 {
        self.evicted_samples
    }

    /// Lexicographic `(route, why)` order, with exact deterministic nearest-rank
    /// quantiles of each retained window: sort ascending and select the 1-based
    /// rank `ceil(percent * n / 100)`. No interpolation; for n=1 both equal the
    /// sole sample. Empty pairs are never stored. At most MAX_WAIT_KEYS entries
    /// and MAX_WAIT_SAMPLES scratch values per entry; no lifetime sample history.
    pub fn quantiles(&self) -> Vec<WaitQuantiles> {
        self.samples
            .iter()
            .map(|((route, why), samples)| {
                let mut sorted: Vec<u64> = samples.iter().copied().collect();
                sorted.sort_unstable();
                let rank = |percent: usize| (percent * sorted.len()).div_ceil(100) - 1;
                WaitQuantiles {
                    route: route.clone(),
                    why: why.clone(),
                    samples: sorted.len(),
                    p50_ms: sorted[rank(50)],
                    p99_ms: sorted[rank(99)],
                }
            })
            .collect()
    }
}

#[derive(Clone)]
struct Queued {
    seq: u64,
    req: Request,
    enqueued_ms: u64,
}

struct Running {
    route: String,
    queued: Queued,
}

#[derive(Default)]
struct RouteState {
    slots: usize,
    running: usize,
    /// Set when a slot is free, work waits and another slot is still decoding.
    wave_opened_ms: Option<u64>,
}

pub struct ThinkQueue {
    cfg: Config,
    routes: BTreeMap<String, RouteState>,
    queue: Vec<Queued>,
    running: BTreeMap<u64, (String, Running)>,
    by_coglet: BTreeMap<String, u64>,
    /// Completion time of each coglet's last think; pruned once recency is 1.
    last_think: BTreeMap<String, u64>,
    next_seq: u64,
    next_ticket: u64,
    clock: u64,
    stats: Stats,
    wait_telemetry: Option<WaitTelemetry>,
}

fn unit(v: f64) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

fn valid_id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

impl ThinkQueue {
    pub fn new(cfg: Config) -> Result<Self, ThinkError> {
        use ThinkError::InvalidConfig as E;
        if cfg.max_queue == 0 || cfg.max_queue > MAX_QUEUE {
            return Err(E("max_queue out of range"));
        }
        if cfg.routes.is_empty() || cfg.routes.len() > MAX_ROUTES {
            return Err(E("route count out of range"));
        }
        for (name, slots) in &cfg.routes {
            if !valid_id(name, MAX_ID_BYTES) {
                return Err(E("invalid route name"));
            }
            if *slots == 0 || *slots > MAX_PARALLEL {
                return Err(E("max_parallel out of range"));
            }
        }
        if !unit(cfg.epsilon) {
            return Err(E("epsilon must be finite in [0,1]"));
        }
        if !unit(cfg.recency_floor) {
            return Err(E("recency_floor must be finite in [0,1]"));
        }
        if cfg.rethink_interval_ms < 2 {
            return Err(E("rethink_interval_ms must be >= 2"));
        }
        let routes = cfg
            .routes
            .iter()
            .map(|(k, s)| {
                (
                    k.clone(),
                    RouteState {
                        slots: *s,
                        ..RouteState::default()
                    },
                )
            })
            .collect();
        Ok(Self {
            cfg,
            routes,
            queue: Vec::new(),
            running: BTreeMap::new(),
            by_coglet: BTreeMap::new(),
            last_think: BTreeMap::new(),
            next_seq: 0,
            next_ticket: 0,
            clock: 0,
            stats: Stats::default(),
            wait_telemetry: None,
        })
    }

    /// Enable bounded wait telemetry, starting with an empty observation window.
    /// Calling this again resets telemetry only; scheduler state is unchanged.
    pub fn with_wait_telemetry(mut self) -> Self {
        self.wait_telemetry = Some(WaitTelemetry::default());
        self
    }

    /// Optional wait distributions alongside aggregate [`Self::stats`] counters.
    pub fn wait_telemetry(&self) -> Option<&WaitTelemetry> {
        self.wait_telemetry.as_ref()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            queued: self.queue.len(),
            running: self.running.len(),
            ..self.stats
        }
    }

    pub fn route_running(&self, route: &str) -> Option<usize> {
        self.routes.get(route).map(|r| r.running)
    }

    /// Recency factor for `coglet` at `now_ms`: floor just after its last think,
    /// rising linearly to 1 over half the rethink interval.
    pub fn recency(&self, coglet: &str, now_ms: u64) -> f64 {
        match self.last_think.get(coglet) {
            None => 1.0,
            Some(&t) => self.recency_at(now_ms.saturating_sub(t)),
        }
    }

    fn recency_at(&self, elapsed_ms: u64) -> f64 {
        let span = self.cfg.rethink_interval_ms / 2;
        if elapsed_ms >= span {
            return 1.0;
        }
        let f = self.cfg.recency_floor;
        f + (1.0 - f) * (elapsed_ms as f64 / span as f64)
    }

    fn tick(&mut self, now_ms: u64) -> Result<(), ThinkError> {
        if now_ms < self.clock {
            return Err(ThinkError::ClockRegressed);
        }
        Ok(())
    }

    fn advance(&mut self, now_ms: u64) {
        self.clock = now_ms;
        let span = self.cfg.rethink_interval_ms / 2;
        self.last_think
            .retain(|_, t| now_ms.saturating_sub(*t) < span);
    }

    /// Queue a think, or drop it when its effective score is below epsilon.
    pub fn submit(&mut self, now_ms: u64, req: Request) -> Result<Admission, ThinkError> {
        use ThinkError::InvalidRequest as E;
        self.tick(now_ms)?;
        if !valid_id(&req.coglet, MAX_ID_BYTES) {
            return Err(E("invalid coglet id"));
        }
        if !unit(req.score) {
            return Err(E("score must be finite in [0,1]"));
        }
        if !valid_id(&req.why, MAX_WHY_BYTES) {
            return Err(E("invalid why"));
        }
        if !self.routes.contains_key(&req.route) {
            return Err(ThinkError::UnknownRoute);
        }
        if self.by_coglet.contains_key(&req.coglet)
            || self.queue.iter().any(|q| q.req.coglet == req.coglet)
        {
            return Err(ThinkError::Duplicate);
        }
        let effective = req.score * self.recency(&req.coglet, now_ms);
        if effective < self.cfg.epsilon {
            self.advance(now_ms);
            self.stats.submitted += 1;
            self.stats.dropped_below_epsilon += 1;
            return Ok(Admission::DroppedBelowEpsilon {
                effective_score: effective,
            });
        }
        if self.queue.len() >= self.cfg.max_queue {
            return Err(ThinkError::QueueFull);
        }
        self.advance(now_ms);
        self.stats.submitted += 1;
        let route = req.route.clone();
        self.queue.push(Queued {
            seq: self.next_seq,
            req,
            enqueued_ms: now_ms,
        });
        self.next_seq += 1;
        self.refresh(&route, now_ms);
        Ok(Admission::Queued {
            effective_score: effective,
        })
    }

    /// Start at most one eligible think, across routes. The synchronous gateway
    /// uses this only AFTER selecting the minimum root virtual service. Ineligible
    /// entries retain their arrival time and occupy no running slot.
    pub fn poll_one(
        &mut self,
        now_ms: u64,
        eligible: impl Fn(&str) -> bool,
    ) -> Result<Option<Start>, ThinkError> {
        self.tick(now_ms)?;
        let best = self
            .queue
            .iter()
            .filter(|q| {
                let r = &self.routes[&q.req.route];
                eligible(&q.req.coglet)
                    && r.running < r.slots
                    && (r.running == 0
                        || r.wave_opened_ms
                            .is_some_and(|t| now_ms.saturating_sub(t) >= self.cfg.batch_wait_ms))
            })
            .min_by(|a, b| {
                let ae = a.req.score * self.recency(&a.req.coglet, now_ms);
                let be = b.req.score * self.recency(&b.req.coglet, now_ms);
                be.total_cmp(&ae)
                    .then(a.req.rank.cmp(&b.req.rank))
                    .then(a.seq.cmp(&b.seq))
                    .then(a.req.coglet.cmp(&b.req.coglet))
            })
            .map(|q| q.req.coglet.clone());
        Ok(self
            .poll_matching(now_ms, |c| best.as_deref() == Some(c))?
            .pop())
    }

    /// Start every think the wave rules allow now, in priority order.
    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<Start>, ThinkError> {
        self.poll_matching(now_ms, |_| true)
    }

    fn poll_matching(
        &mut self,
        now_ms: u64,
        eligible: impl Fn(&str) -> bool,
    ) -> Result<Vec<Start>, ThinkError> {
        self.tick(now_ms)?;
        self.advance(now_ms);
        let mut started = Vec::new();
        let names: Vec<String> = self.routes.keys().cloned().collect();
        for name in names {
            let rs = &self.routes[&name];
            let free = rs.slots - rs.running;
            let reason = if rs.running == 0 {
                StartReason::Idle
            } else if rs
                .wave_opened_ms
                .is_some_and(|t| now_ms.saturating_sub(t) >= self.cfg.batch_wait_ms)
            {
                StartReason::BatchWait
            } else {
                continue;
            };
            let mut order: Vec<(f64, u64, u64, usize)> = self
                .queue
                .iter()
                .enumerate()
                .filter(|(_, q)| q.req.route == name && eligible(&q.req.coglet))
                .map(|(i, q)| {
                    let eff = q.req.score * self.recency(&q.req.coglet, now_ms);
                    (eff, q.req.rank, q.seq, i)
                })
                .collect();
            order.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then(a.1.cmp(&b.1))
                    .then(a.2.cmp(&b.2))
                    .then_with(|| self.queue[a.3].req.coglet.cmp(&self.queue[b.3].req.coglet))
            });
            order.truncate(free);
            let mut take: Vec<(usize, f64)> = order.iter().map(|o| (o.3, o.0)).collect();
            // Start in priority order, but remove from the queue back to front.
            let picked: Vec<(f64, Queued)> = {
                let eff: BTreeMap<usize, f64> = take.iter().copied().collect();
                take.sort_by_key(|a| std::cmp::Reverse(a.0));
                let mut removed: BTreeMap<usize, Queued> = take
                    .iter()
                    .map(|(i, _)| (*i, self.queue.remove(*i)))
                    .collect();
                order
                    .iter()
                    .map(|o| (eff[&o.3], removed.remove(&o.3).expect("picked once")))
                    .collect()
            };
            for (effective_score, q) in picked {
                let ticket = Ticket(self.next_ticket);
                self.next_ticket += 1;
                self.running.insert(
                    ticket.0,
                    (
                        q.req.coglet.clone(),
                        Running {
                            route: name.clone(),
                            queued: q.clone(),
                        },
                    ),
                );
                self.by_coglet.insert(q.req.coglet.clone(), ticket.0);
                self.routes.get_mut(&name).expect("route").running += 1;
                self.stats.started += 1;
                started.push(Start {
                    ticket,
                    coglet: q.req.coglet,
                    route: name.clone(),
                    score: q.req.score,
                    effective_score,
                    why: q.req.why,
                    reason,
                    waited_ms: now_ms.saturating_sub(q.enqueued_ms),
                });
            }
            self.refresh(&name, now_ms);
        }
        if let Some(telemetry) = &mut self.wait_telemetry {
            for start in &started {
                telemetry.observe(start);
            }
        }
        Ok(started)
    }

    /// Earliest host time at which [`poll`](Self::poll) can start something, for the
    /// host to arm its own timer. `None` when nothing can start without a new
    /// submission or completion.
    pub fn next_wake(&self) -> Option<u64> {
        self.routes
            .iter()
            .filter(|(name, _)| self.queue.iter().any(|q| &q.req.route == *name))
            .filter(|(_, rs)| rs.running < rs.slots)
            .map(|(_, rs)| {
                if rs.running == 0 {
                    self.clock
                } else {
                    rs.wave_opened_ms
                        .map_or(self.clock, |t| t.saturating_add(self.cfg.batch_wait_ms))
                        .max(self.clock)
                }
            })
            .min()
    }

    /// Release an unclaimed dispatch without losing its priority or arrival order.
    /// A temporary authority/budget refusal is not cancellation or completion.
    pub(crate) fn defer(&mut self, now_ms: u64, ticket: Ticket) -> Result<(), ThinkError> {
        self.tick(now_ms)?;
        let (coglet, run) = self.running.remove(&ticket.0).ok_or(ThinkError::NotFound)?;
        self.by_coglet.remove(&coglet);
        self.routes.get_mut(&run.route).expect("route").running -= 1;
        self.queue.push(run.queued);
        self.advance(now_ms);
        self.refresh(&run.route, now_ms);
        Ok(())
    }

    /// Explicitly release the slot of a finished think (success or failure).
    pub fn complete(&mut self, now_ms: u64, ticket: Ticket) -> Result<(), ThinkError> {
        self.tick(now_ms)?;
        let (coglet, run) = self.running.remove(&ticket.0).ok_or(ThinkError::NotFound)?;
        self.by_coglet.remove(&coglet);
        self.routes.get_mut(&run.route).expect("route").running -= 1;
        self.advance(now_ms);
        self.last_think.insert(coglet, now_ms);
        self.stats.completed += 1;
        self.refresh(&run.route, now_ms);
        Ok(())
    }

    /// Cancel a queued or running think by coglet. A cancelled think does not count
    /// as a think for recency.
    pub fn cancel(&mut self, now_ms: u64, coglet: &str) -> Result<Cancelled, ThinkError> {
        self.tick(now_ms)?;
        if let Some(i) = self.queue.iter().position(|q| q.req.coglet == coglet) {
            let q = self.queue.remove(i);
            self.advance(now_ms);
            self.stats.cancelled += 1;
            self.refresh(&q.req.route, now_ms);
            return Ok(Cancelled::Queued);
        }
        let ticket = *self.by_coglet.get(coglet).ok_or(ThinkError::NotFound)?;
        let (_, run) = self.running.remove(&ticket).ok_or(ThinkError::NotFound)?;
        self.by_coglet.remove(coglet);
        self.routes.get_mut(&run.route).expect("route").running -= 1;
        self.advance(now_ms);
        self.stats.cancelled += 1;
        self.refresh(&run.route, now_ms);
        Ok(Cancelled::Running)
    }

    /// Re-derive the batch window for a route after any change.
    fn refresh(&mut self, route: &str, now_ms: u64) {
        let waiting = self.queue.iter().any(|q| q.req.route == route);
        let rs = self.routes.get_mut(route).expect("route");
        let open = waiting && rs.running > 0 && rs.running < rs.slots;
        rs.wave_opened_ms = match (open, rs.wave_opened_ms) {
            (true, None) => Some(now_ms),
            (true, keep) => keep,
            (false, _) => None,
        };
    }
}
