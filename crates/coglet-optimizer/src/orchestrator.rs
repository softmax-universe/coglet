//! Single scheduling owner. Ledger snapshots are NOT reservations: every actual
//! request must still go through Gateway::enqueue. A host must enforce a turn's
//! ceiling across all its provider calls. This scheduler additionally charges
//! every admitted ceiling for its entire lifetime (including preempted turns),
//! conservatively on top of current ledger exposure. It never refunds guesses
//! on completion or trusts caller-reported costs. Create one owner per account
//! and budget window; do not recreate it to recover spend headroom.
use coglet_llm::{Gateway, Ledger};

pub const PREEMPT_WITHIN_MS: u64 = 60_000;
pub const MAX_WAITING: usize = 32;
pub const MAX_BRIEF_BYTES: usize = 4096;
pub const MAX_ABOUT_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    Scanner,
    Metacognition,
    EpisodeEnd,
    Review,
    Sleep,
    Operator,
    Gate,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Deferred,
    StalledNow,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub asker: Asker,
    pub urgency: Urgency,
    /// Deduplication key across askers, within this account/scheduling owner.
    pub about: String,
    pub brief: String,
    /// Hard upper bound in the Ledger's integer micro-units, not a float estimate.
    pub ceiling: i64,
}
impl Request {
    fn valid(&self) -> bool {
        self.ceiling > 0
            && !self.about.trim().is_empty()
            && self.about.len() <= MAX_ABOUT_BYTES
            && !self.brief.trim().is_empty()
            && self.brief.len() <= MAX_BRIEF_BYTES
            && self.about == self.about.trim()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub id: u64,
    pub urgency: Urgency,
    pub about: Vec<String>,
    pub brief: String,
    pub ceiling: i64,
    pub started_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ruling {
    Start(Turn),
    Waits,
    Covered,
    Replace { stopped: u64, turn: Turn },
    CapReached,
}

/// A read-only ledger adapter. Production uses Gateway directly; it has no
/// caller-supplied spent/cap argument to accidentally omit reserved exposure.
pub trait SpendLedger {
    fn read_ledger(&self, account: &str) -> Result<Ledger, String>;
}
impl SpendLedger for Gateway {
    fn read_ledger(&self, account: &str) -> Result<Ledger, String> {
        self.ledger(account)
    }
}
#[derive(Debug)]
pub struct Orchestrator {
    account: String,
    cap: i64,
    charged: i64,
    next_id: u64,
    now_ms: u64,
    running: Option<Turn>,
    waiting: Vec<Request>,
}
impl Orchestrator {
    pub fn new(account: String, cap: i64) -> Result<Self, String> {
        if account.is_empty() || cap < 0 {
            return Err("invalid account/cap".into());
        }
        Ok(Self {
            account,
            cap,
            charged: 0,
            next_id: 1,
            now_ms: 0,
            running: None,
            waiting: Vec::new(),
        })
    }
    pub fn running(&self) -> Option<&Turn> {
        self.running.as_ref()
    }
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }
    pub fn charged(&self) -> i64 {
        self.charged
    }
    fn clock(&self, now: u64) -> Result<(), String> {
        if now < self.now_ms {
            Err("logical clock regressed".into())
        } else {
            Ok(())
        }
    }
    fn permits(&self, ledger: &impl SpendLedger, cost: i64) -> Result<bool, String> {
        let l = ledger.read_ledger(&self.account)?;
        if l.budget < 0 || l.spent < 0 || l.reserved < 0 || cost <= 0 {
            return Ok(false);
        }
        Ok(l.spent
            .checked_add(l.reserved)
            .and_then(|n| n.checked_add(self.charged))
            .and_then(|n| n.checked_add(cost))
            .is_some_and(|n| n <= self.cap.min(l.budget)))
    }
    fn total(requests: &[Request]) -> Option<i64> {
        requests
            .iter()
            .try_fold(0i64, |n, r| n.checked_add(r.ceiling))
    }
    fn start(&mut self, mut requests: Vec<Request>, now: u64, cost: i64) -> Turn {
        requests.sort_by_key(|r| std::cmp::Reverse(r.urgency));
        let turn = Turn {
            id: self.next_id,
            urgency: requests[0].urgency,
            about: requests.iter().map(|r| r.about.clone()).collect(),
            brief: requests
                .iter()
                .map(|r| r.brief.trim())
                .collect::<Vec<_>>()
                .join("\n\n"),
            ceiling: cost,
            started_ms: now,
        };
        self.next_id += 1;
        self.charged += cost; // checked by permits, bounded by cap
        self.running = Some(turn.clone());
        self.now_ms = now;
        turn
    }
    /// Refusals/errors leave queues, clock and running identity unchanged.
    pub fn ask(
        &mut self,
        request: Request,
        now: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Ruling, String> {
        self.clock(now)?;
        if !request.valid() {
            return Err("invalid request".into());
        }
        if self
            .running
            .as_ref()
            .is_some_and(|t| t.about.contains(&request.about))
            || self.waiting.iter().any(|r| r.about == request.about)
        {
            return Ok(Ruling::Covered);
        }
        let replace = self
            .running
            .as_ref()
            .is_some_and(|t| request.urgency > t.urgency && now - t.started_ms < PREEMPT_WITHIN_MS);
        let mut requests = self.waiting.clone();
        if requests.len() >= MAX_WAITING {
            return Err("waiting queue full".into());
        }
        requests.push(request);
        // On replacement retain BOTH the interrupted work and all waiting briefs.
        if replace {
            let t = self.running.as_ref().unwrap();
            // Expand the old turn as one bounded aggregate below, keeping its keys.
            let cost = Self::total(&requests).and_then(|n| n.checked_add(t.ceiling));
            let Some(cost) = cost else {
                return Ok(Ruling::CapReached);
            };
            if !self.permits(ledger, cost)? {
                return Ok(Ruling::CapReached);
            }
            if self.next_id == u64::MAX {
                return Err("turn identity exhausted".into());
            }
            let old = t.clone();
            let mut turn = self.start(requests, now, cost);
            turn.brief.push_str("\n\n");
            turn.brief.push_str(&old.brief);
            turn.about.extend(old.about);
            self.running = Some(turn.clone());
            self.waiting.clear();
            return Ok(Ruling::Replace {
                stopped: old.id,
                turn,
            });
        }
        let Some(cost) = Self::total(&requests) else {
            return Ok(Ruling::CapReached);
        };
        if !self.permits(ledger, cost)? {
            return Ok(Ruling::CapReached);
        }
        if self.running.is_some() {
            self.waiting = requests;
            self.now_ms = now;
            return Ok(Ruling::Waits);
        }
        if self.next_id == u64::MAX {
            return Err("turn identity exhausted".into());
        }
        let turn = self.start(requests, now, cost);
        self.waiting.clear();
        Ok(Ruling::Start(turn))
    }
    /// Complete only the current identity. A delayed preempted completion cannot
    /// end its successor. On cap refusal waiting work is retained for operator
    /// budget changes; `resume` rechecks the live ledger before starting it.
    pub fn turn_ended(
        &mut self,
        id: u64,
        now: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Option<Ruling>, String> {
        self.clock(now)?;
        if self.running.as_ref().map(|t| t.id) != Some(id) {
            return Err("stale turn completion".into());
        }
        let ruling = self.next_waiting(now, ledger)?;
        if !matches!(ruling, Some(Ruling::Start(_))) {
            self.running = None;
            self.now_ms = now;
        }
        Ok(ruling)
    }
    pub fn resume(
        &mut self,
        now: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Option<Ruling>, String> {
        self.clock(now)?;
        if self.running.is_some() {
            return Err("turn still running".into());
        }
        self.next_waiting(now, ledger)
    }
    fn next_waiting(
        &mut self,
        now: u64,
        ledger: &impl SpendLedger,
    ) -> Result<Option<Ruling>, String> {
        if self.waiting.is_empty() {
            return Ok(None);
        }
        let Some(cost) = Self::total(&self.waiting) else {
            return Ok(Some(Ruling::CapReached));
        };
        if !self.permits(ledger, cost)? {
            return Ok(Some(Ruling::CapReached));
        }
        if self.next_id == u64::MAX {
            return Err("turn identity exhausted".into());
        }
        let requests = std::mem::take(&mut self.waiting);
        Ok(Some(Ruling::Start(self.start(requests, now, cost))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct LedgerAt(i64, i64, i64);
    impl SpendLedger for LedgerAt {
        fn read_ledger(&self, _: &str) -> Result<Ledger, String> {
            Ok(Ledger {
                budget: self.0,
                spent: self.1,
                reserved: self.2,
            })
        }
    }
    fn req(key: &str, urgency: Urgency) -> Request {
        Request {
            asker: Asker::Scanner,
            urgency,
            about: key.into(),
            brief: format!("fix {key}"),
            ceiling: 10,
        }
    }
    fn owner(cap: i64) -> Orchestrator {
        Orchestrator::new(format!("coglet:{}", "a".repeat(64)), cap).unwrap()
    }
    #[test]
    fn dedup_and_merge_urgent_first() {
        let l = LedgerAt(1000, 0, 0);
        let mut o = owner(1000);
        assert!(matches!(
            o.ask(req("a", Urgency::StalledNow), 0, &l).unwrap(),
            Ruling::Start(_)
        ));
        assert_eq!(
            o.ask(req("a", Urgency::Deferred), 1, &l).unwrap(),
            Ruling::Covered
        );
        assert_eq!(
            o.ask(req("b", Urgency::Deferred), 2, &l).unwrap(),
            Ruling::Waits
        );
        assert_eq!(
            o.ask(req("b", Urgency::Deferred), 3, &l).unwrap(),
            Ruling::Covered
        );
        assert_eq!(
            o.ask(req("c", Urgency::StalledNow), 4, &l).unwrap(),
            Ruling::Waits
        );
        let Some(Ruling::Start(t)) = o.turn_ended(1, 5, &l).unwrap() else {
            panic!()
        };
        assert_eq!(t.about, ["c", "b"]);
        assert_eq!(t.brief, "fix c\n\nfix b");
        assert_eq!(t.ceiling, 20);
        assert_eq!(o.waiting(), 0);
        assert_eq!(o.turn_ended(t.id, 6, &l).unwrap(), None);
    }
    #[test]
    fn exact_preemption_boundary_and_stale_completion() {
        for (age, preempt) in [(0, true), (59_999, true), (60_000, false), (60_001, false)] {
            let l = LedgerAt(1000, 0, 0);
            let mut o = owner(1000);
            o.ask(req("a", Urgency::Deferred), 0, &l).unwrap();
            o.ask(req("b", Urgency::Deferred), 0, &l).unwrap();
            let ruling = o.ask(req("c", Urgency::StalledNow), age, &l).unwrap();
            if preempt {
                let Ruling::Replace { stopped, turn } = ruling else {
                    panic!()
                };
                assert_eq!(stopped, 1);
                assert_eq!(turn.about, ["c", "b", "a"]);
                assert_eq!(turn.brief, "fix c\n\nfix b\n\nfix a");
                assert_eq!(turn.ceiling, 30);
                assert!(o.turn_ended(1, age, &l).is_err());
                assert_eq!(o.running(), Some(&turn));
                assert_eq!(o.charged(), 40);
            } else {
                assert_eq!(ruling, Ruling::Waits);
            }
        }
    }
    #[test]
    fn cap_counts_reserved_merged_and_preempted_spend() {
        for l in [
            LedgerAt(100, 100, 0),
            LedgerAt(100, 0, 100),
            LedgerAt(100, i64::MAX, 1),
            LedgerAt(100, -1, 0),
        ] {
            let mut o = owner(100);
            assert_eq!(
                o.ask(req("a", Urgency::Deferred), 0, &l).unwrap(),
                Ruling::CapReached
            );
            assert_eq!(o.charged(), 0);
            assert!(o.running().is_none());
        }
        let l = LedgerAt(100, 0, 0);
        let mut o = owner(30);
        o.ask(req("a", Urgency::Deferred), 0, &l).unwrap();
        o.ask(req("b", Urgency::Deferred), 1, &l).unwrap();
        // Replacement needs a+b+c=30 in addition to already charged 10.
        assert_eq!(
            o.ask(req("c", Urgency::StalledNow), 2, &l).unwrap(),
            Ruling::CapReached
        );
        assert_eq!(o.waiting(), 1);
        assert_eq!(o.running().unwrap().id, 1);
        assert_eq!(
            o.turn_ended(1, 3, &LedgerAt(100, 25, 0)).unwrap(),
            Some(Ruling::CapReached)
        );
        assert_eq!(o.waiting(), 1);
        assert!(o.running().is_none());
        assert!(matches!(o.resume(4, &l).unwrap(), Some(Ruling::Start(_))));
        assert_eq!(o.charged(), 20);
    }
    #[test]
    fn errors_are_atomic_and_queue_bounded() {
        struct Broken;
        impl SpendLedger for Broken {
            fn read_ledger(&self, _: &str) -> Result<Ledger, String> {
                Err("offline".into())
            }
        }
        let mut o = owner(10000);
        let l = LedgerAt(10000, 0, 0);
        assert!(o.ask(req("a", Urgency::Deferred), 10, &Broken).is_err());
        assert!(o.running().is_none());
        assert_eq!(o.now_ms, 0);
        o.ask(req("a", Urgency::StalledNow), 10, &l).unwrap();
        assert!(o.ask(req("b", Urgency::Deferred), 9, &l).is_err());
        for n in 0..MAX_WAITING {
            o.ask(req(&format!("q{n}"), Urgency::Deferred), 11, &l)
                .unwrap();
        }
        assert!(o.ask(req("overflow", Urgency::Deferred), 12, &l).is_err());
        assert_eq!(o.waiting(), MAX_WAITING);
        assert!(o.turn_ended(1, 12, &Broken).is_err());
        assert_eq!(o.running().unwrap().id, 1);
        assert_eq!(o.waiting(), MAX_WAITING);
    }
    #[test]
    fn real_gateway_reserved_and_settled_exposure_refuse_turns() {
        use coglet_llm::{Admission, Completion, Route};
        use serde_json::json;
        let account = format!("coglet:{}", "a".repeat(64));
        let id = "b".repeat(32);
        let mut g = Gateway::open(
            ":memory:",
            std::collections::BTreeMap::from([(
                "small".into(),
                Route {
                    provider: "local".into(),
                    ceiling: 20,
                },
            )]),
        )
        .unwrap();
        g.set_budget(&account, 25).unwrap();
        g.enqueue_at(Admission { coglet: &account, llm_complete_granted: true }, &json!({"id":id,"correlation_id":"c".repeat(32),"capability":"llm.complete","model":"small","input":{"prompt":"hi"}}), 100).unwrap();
        assert_eq!(g.ledger(&account).unwrap().reserved, 20);
        let mut o = owner(100);
        assert_eq!(
            o.ask(req("reserved", Urgency::Deferred), 0, &g).unwrap(),
            Ruling::CapReached
        );
        g.dispatch_next(|_| {
            Ok(Completion {
                reply: json!({"request_id":id,"status":"succeeded","output":{"text":"ok"}}),
                cost: 18,
            })
        })
        .unwrap();
        assert_eq!(
            g.ledger(&account).unwrap(),
            Ledger {
                budget: 25,
                spent: 18,
                reserved: 0
            }
        );
        assert_eq!(
            o.ask(req("settled", Urgency::Deferred), 1, &g).unwrap(),
            Ruling::CapReached
        );
        assert_eq!(o.charged(), 0);
    }
    #[test]
    fn real_gateway_budget_is_read_without_provider_calls() {
        let mut gateway = Gateway::open(":memory:", Default::default()).unwrap();
        gateway
            .set_budget(&format!("coglet:{}", "a".repeat(64)), 20)
            .unwrap();
        let mut o = owner(100);
        o.ask(req("a", Urgency::Deferred), 0, &gateway).unwrap();
        o.turn_ended(1, 1, &gateway).unwrap();
        o.ask(req("b", Urgency::Deferred), 2, &gateway).unwrap();
        o.turn_ended(2, 3, &gateway).unwrap();
        assert_eq!(
            o.ask(req("c", Urgency::Deferred), 4, &gateway).unwrap(),
            Ruling::CapReached
        );
        assert_eq!(
            gateway
                .ledger(&format!("coglet:{}", "a".repeat(64)))
                .unwrap(),
            Ledger {
                budget: 20,
                spent: 0,
                reserved: 0
            }
        );
        assert!(
            owner(100)
                .ask(
                    req("a", Urgency::Deferred),
                    0,
                    &Gateway::open(":memory:", Default::default()).unwrap()
                )
                .is_err()
        );
    }
}
