//! Deterministic reference counter policy, not a product policy.
use coglet_fast_loop::policy::{
    ExpectedResult, GuardedConfig, GuardedController, GuardedLoop, PredictedAction, SurfaceState,
};
use coglet_fast_loop::{Budget, Exhausted};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const COGLET: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
pub const AUTHORITY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CounterPolicy {
    pub delta: i64,
}
pub struct Counter;
impl GuardedController for Counter {
    type Policy = CounterPolicy;
    fn observation_kind(&self) -> &str {
        "counter.state"
    }
    fn fast_step(
        &self,
        obs: &Value,
        policy: &CounterPolicy,
        _: &SurfaceState,
        budget: &mut Budget,
    ) -> Result<Option<PredictedAction>, Exhausted> {
        budget.charge(1)?;
        let Some(count) = obs["count"].as_i64() else {
            return Ok(None);
        };
        let Some(next) = count.checked_add(policy.delta) else {
            return Ok(None);
        };
        Ok(Some(PredictedAction {
            kind: "counter.add".into(),
            rule: "increment".into(),
            args: Map::from_iter([
                ("delta".into(), json!(policy.delta)),
                ("from".into(), json!(count)),
            ]),
            expected: ExpectedResult::Equals {
                pointer: "/count".into(),
                value: json!(next),
            },
        }))
    }
}
pub fn driver() -> GuardedLoop<Counter> {
    GuardedLoop::new(
        Counter,
        GuardedConfig {
            coglet: COGLET.into(),
            policy_authority: AUTHORITY.into(),
            llm_sender: AUTHORITY.into(),
            route: "planner".into(),
            tick_budget: 8,
            request_timeout_ticks: 1,
            action_deadline_us: 1_000_000,
        },
    )
}
#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    driver().wake(ctx, events)
}
