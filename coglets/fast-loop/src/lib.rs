//! Deterministic reference counter policy, not a product policy.
pub mod attention;
pub mod routing;
use coglet_fast_loop::policy::{
    ExpectedResult, GuardedConfig, GuardedController, GuardedLoop, PredictedAction, SurfaceState,
};
use coglet_fast_loop::{Budget, Exhausted};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const COGLET: &str = "coglet:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
pub const AUTHORITY: &str = "hub:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
pub const USER: &str = "hub:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
pub const WORLD: &str = "surface:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const SLOW: &str = "coglet:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub const BODY: &str = "surface:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

/// Reference installed bindings. Products supply their own reviewed local skills
/// and exact source pins; requests cannot select arbitrary capabilities/arguments.
pub fn live_driver() -> routing::Router {
    routing::Router(routing::Config {
        coglet: COGLET.into(),
        user: USER.into(),
        llm_sender: AUTHORITY.into(),
        world: WORLD.into(),
        slow: SLOW.into(),
        body: BODY.into(),
        action_deadline_us: 1_000_000,
        fast_hedge_ms: 1500,
        skills: [
            ("stop", "body.stop", 3, false),
            ("hazard", "body.avoid", 2, false),
            ("come here", "body.come", 1, false),
            ("wait", "body.wait", 1, true),
            ("advance", "body.advance", 0, false),
        ]
        .into_iter()
        .map(
            |(trigger, capability, priority, preserves_cursor)| routing::Skill {
                trigger: trigger.into(),
                capability: capability.into(),
                priority,
                preserves_cursor,
                args: Default::default(),
                expected: if trigger == "advance" {
                    ExpectedResult::Changed {
                        pointer: "/position".into(),
                    }
                } else {
                    ExpectedResult::Equals {
                        pointer: format!("/{trigger}"),
                        value: json!(true),
                    }
                },
            },
        )
        .collect(),
    })
}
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
    // An opted-in router reads this wake's window, so attention runs first.
    let opted_in = attention::routes(ctx)?;
    let prompt = if opted_in {
        attention::wake(ctx, events)?;
        attention::router_prompt(ctx)?
    } else {
        None
    };
    live_driver().wake_with(ctx, events, prompt)?;
    // Advance both inbox offsets on every wake, not only guarded observations.
    driver().wake(ctx, events)?;
    if opted_in {
        Ok(())
    } else {
        attention::wake(ctx, events)
    }
}
