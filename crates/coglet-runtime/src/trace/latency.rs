//! Bounded, payload-free, process-local turn telemetry. Instants never cross a
//! process boundary; client render latency must be measured by the client.
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Instant};

#[derive(Clone, Debug, Default)]
pub struct Measurements {
    pub input_to_hud_ms: Option<u64>,
    pub submit_to_ack_ms: Option<u64>,
    pub submit_to_first_reply_ms: Option<u64>,
    pub submit_to_first_action_ms: Option<u64>,
    pub preflight_ms: Option<u64>,
    pub llm_ttft_ms: Option<u64>,
    pub llm_total_ms: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub adapter_ms: Option<u64>,
}
impl Measurements {
    pub fn snapshot(&self) -> Value {
        json!({"input_to_hud_ms":self.input_to_hud_ms,
            "submit_to_ack_ms":self.submit_to_ack_ms,
            "submit_to_first_reply_ms":self.submit_to_first_reply_ms,
            "submit_to_first_action_ms":self.submit_to_first_action_ms,
            "preflight_ms":self.preflight_ms,"llm_ttft_ms":self.llm_ttft_ms,
            "llm_total_ms":self.llm_total_ms,"prompt_tokens":self.prompt_tokens,
            "cached_tokens":self.cached_tokens,"adapter_ms":self.adapter_ms})
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Milestone {
    FirstReply,
    FirstAction,
}
#[derive(Clone, Debug)]
struct Turn {
    target: String,
    id: String,
    submitted: Instant,
    measurements: Measurements,
}
/// Last 128 admissions, including incomplete turns. Missing samples remain null
/// (not zero) and do not contribute to quantiles. Oldest admissions are evicted.
#[derive(Debug, Default)]
pub struct TurnLatency {
    turns: VecDeque<Turn>,
}
impl TurnLatency {
    pub const CAPACITY: usize = 128;
    /// Idempotent while retained. No I/O, model work or prior-turn drain occurs.
    pub fn admit(&mut self, target: &str, id: &str, submitted: Instant) -> Option<Value> {
        if self.turns.iter().any(|t| t.target == target && t.id == id) {
            return None;
        }
        let ack = elapsed(submitted, Instant::now());
        self.turns.push_back(Turn {
            target: target.into(),
            id: id.into(),
            submitted,
            measurements: Measurements {
                submit_to_ack_ms: Some(ack),
                ..Default::default()
            },
        });
        if self.turns.len() > Self::CAPACITY {
            self.turns.pop_front();
        }
        Some(json!({"kind":"turn.ack","target":target,"turn":id,
            "state":"thinking","indicator":"💭","submit_to_ack_ms":ack}))
    }
    pub fn milestone(&mut self, target: &str, id: &str, milestone: Milestone) -> bool {
        let Some(t) = self
            .turns
            .iter_mut()
            .find(|t| t.target == target && t.id == id)
        else {
            return false;
        };
        let ms = elapsed(t.submitted, Instant::now());
        let slot = match milestone {
            Milestone::FirstReply => &mut t.measurements.submit_to_first_reply_ms,
            Milestone::FirstAction => &mut t.measurements.submit_to_first_action_ms,
        };
        slot.get_or_insert(ms);
        true
    }
    /// True once a retained turn already holds a provider token sample, so a
    /// caller can tell whether a later `stages` call is the first (winning) one.
    pub fn has_prompt_tokens(&self, target: &str, id: &str) -> bool {
        self.turns
            .iter()
            .find(|t| t.target == target && t.id == id)
            .is_some_and(|t| t.measurements.prompt_tokens.is_some())
    }
    /// Producer-sampled stages. Preflight starts AFTER any prior-turn drain;
    /// token counts come from provider usage, including an explicit zero cache hit.
    /// Missing/unsupported provider usage stays None. First samples win.
    pub fn stages(&mut self, target: &str, id: &str, samples: Measurements) -> bool {
        let Some(t) = self
            .turns
            .iter_mut()
            .find(|t| t.target == target && t.id == id)
        else {
            return false;
        };
        macro_rules! set { ($($f:ident),*) => { $(if t.measurements.$f.is_none() { t.measurements.$f = samples.$f; })* }; }
        set!(
            input_to_hud_ms,
            preflight_ms,
            llm_ttft_ms,
            llm_total_ms,
            prompt_tokens,
            cached_tokens,
            adapter_ms
        );
        true
    }
    /// Filter before aggregation: one surface cannot receive another's samples.
    pub fn snapshot(&self, target: &str) -> Value {
        let turns: Vec<_> = self
            .turns
            .iter()
            .filter(|t| t.target == target)
            .map(|t| json!({"turn":t.id,"measurements":t.measurements.snapshot()}))
            .collect();
        let mut summaries = serde_json::Map::new();
        for key in [
            "input_to_hud_ms",
            "submit_to_ack_ms",
            "submit_to_first_reply_ms",
            "submit_to_first_action_ms",
            "preflight_ms",
            "llm_ttft_ms",
            "llm_total_ms",
            "prompt_tokens",
            "cached_tokens",
            "adapter_ms",
        ] {
            let mut values: Vec<u64> = turns
                .iter()
                .filter_map(|t| t["measurements"][key].as_u64())
                .collect();
            values.sort_unstable();
            let percentile = |p: usize| {
                values
                    .get((values.len() * p).div_ceil(100).saturating_sub(1))
                    .copied()
            };
            summaries.insert(
                key.into(),
                json!({"count":values.len(),"p50":percentile(50),"p95":percentile(95)}),
            );
        }
        json!({"capacity":Self::CAPACITY,"turns":turns,"rolling":summaries})
    }
}
fn elapsed(start: Instant, end: Instant) -> u64 {
    u64::try_from(end.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rolling_nearest_rank_excludes_missing_and_is_target_scoped() {
        let mut trace = TurnLatency::default();
        for i in 1..=200 {
            trace.admit("a", &i.to_string(), Instant::now());
            trace.stages(
                "a",
                &i.to_string(),
                Measurements {
                    input_to_hud_ms: Some(i),
                    ..Default::default()
                },
            );
        }
        trace.admit("b", "foreign", Instant::now());
        let s = trace.snapshot("a");
        assert_eq!(s["turns"].as_array().unwrap().len(), 127);
        assert_eq!(
            s["rolling"]["input_to_hud_ms"],
            json!({"count":127,"p50":137,"p95":194})
        );
        assert_eq!(
            s["rolling"]["llm_ttft_ms"],
            json!({"count":0,"p50":null,"p95":null})
        );
    }
    #[test]
    fn first_observations_win_and_milestones_follow_ack() {
        let mut trace = TurnLatency::default();
        let start = Instant::now();
        let ack = trace.admit("a", "turn", start).unwrap();
        assert!(ack["submit_to_ack_ms"].as_u64().unwrap() < 250);
        assert!(trace.admit("a", "turn", start).is_none());
        trace.milestone("a", "turn", Milestone::FirstReply);
        trace.milestone("a", "turn", Milestone::FirstAction);
        trace.stages(
            "a",
            "turn",
            Measurements {
                prompt_tokens: Some(42),
                cached_tokens: Some(0),
                ..Default::default()
            },
        );
        let s = trace.snapshot("a");
        let m = &s["turns"][0]["measurements"];
        assert!(m["submit_to_ack_ms"].as_u64() <= m["submit_to_first_reply_ms"].as_u64());
        assert!(m["submit_to_first_reply_ms"].as_u64() <= m["submit_to_first_action_ms"].as_u64());
        assert_eq!(m["prompt_tokens"], 42);
        assert_eq!(m["cached_tokens"], 0);
    }
}
