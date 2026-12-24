//! Reference opt-in capsule executor. Every input is a `runtime.inbox` wake:
//! `skill.invoke {params, state}` starts the pinned capsule, and each
//! `action.outcome {result: {state}}` advances it by one region. The warm path
//! makes no model call. Anything unexpected (guard, failed or rejected action,
//! refused emit) hands off once to `llm.complete`, naming the source skill, and
//! ends the invocation. One invocation runs at a time.
//!
//! Run: cargo test --locked -p coglet-cli --test skill_capsule
use coglet_guest_rust::skill_capsule::{CapsuleError, SkillCapsule};
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use serde_json::{Map, Value, json};

const TRACE: &[u8] = include_bytes!("trace.json");
const PROGRESS: &str = "/data/capsule.json";

#[coglet]
fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let capsule = SkillCapsule::compile(TRACE).map_err(invalid)?;
    for event in events {
        let wake = serde_json::to_value(event).map_err(invalid)?;
        if wake["kind"] != "runtime.inbox" {
            continue;
        }
        let inbox = ctx
            .read_file("/data/inbox.jsonl")?
            .ok_or(HostError::InvalidArgument)?;
        let index = wake["payload"]["index"]
            .as_u64()
            .ok_or(HostError::InvalidArgument)?;
        let line = inbox
            .split(|b| *b == b'\n')
            .nth(index as usize)
            .ok_or(HostError::InvalidArgument)?;
        let message: Value = serde_json::from_slice(line).map_err(invalid)?;
        deliver(ctx, &capsule, &wake["source"], &message["event"])?;
    }
    Ok(())
}

fn deliver<H: Host>(
    ctx: &mut Context<'_, H>,
    capsule: &SkillCapsule,
    coglet: &Value,
    event: &Value,
) -> Result<(), HostError> {
    let mut progress: Value = match ctx.read_file(PROGRESS)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(invalid)?,
        None => Value::Null,
    };
    let awaiting = progress["phase"] == "awaiting";
    let payload = &event["payload"];
    match event["kind"].as_str() {
        Some("skill.invoke") if !awaiting => {
            let params = serde_json::to_vec(&payload["params"]).map_err(invalid)?;
            let state = serde_json::to_vec(&payload["state"]).map_err(invalid)?;
            let (params, state) = capsule.inputs(&params, &state).map_err(invalid)?;
            progress = json!({"region":0,"params":params,"state":state,
                "correlation":event["correlation_id"]});
            next(ctx, capsule, coglet, progress)
        }
        Some(kind @ ("action.outcome" | "runtime.action_rejected"))
            if awaiting && payload["id"] == progress["action"] =>
        {
            if kind != "action.outcome" || payload["status"] != "succeeded" {
                return hand_off(ctx, capsule, progress, "action failed");
            }
            let region = region(&progress)?;
            let observed = serde_json::to_vec(&payload["result"]["state"]).map_err(invalid)?;
            let Ok(state) = capsule.observe(region, &progress["params"], &observed) else {
                return hand_off(ctx, capsule, progress, "postcondition");
            };
            progress["state"] = state;
            progress["region"] = json!(region + 1);
            next(ctx, capsule, coglet, progress)
        }
        // Model replies, stale outcomes and overlapping invocations do nothing.
        _ => Ok(()),
    }
}

/// Emit the current region's action, finish, or hand off.
fn next<H: Host>(
    ctx: &mut Context<'_, H>,
    capsule: &SkillCapsule,
    coglet: &Value,
    mut progress: Value,
) -> Result<(), HostError> {
    let action = match capsule.action(region(&progress)?, &progress["params"], &progress["state"]) {
        None => {
            progress["phase"] = json!("done");
            return save(ctx, &progress);
        }
        Some(Err(reason)) => return hand_off(ctx, capsule, progress, reason),
        Some(Ok(action)) => action,
    };
    let Some(args) = profile(&action.args).filter(Value::is_object) else {
        return hand_off(ctx, capsule, progress, "unrepresentable arguments");
    };
    let id = ctx.next_id()?;
    let deadline = ctx.logical_time.saturating_add(60_000_000);
    let request = serde_json::from_value(json!({"id":id,"coglet":coglet,
        "capability":action.op,"args":args,"deadline":deadline,
        "correlation_id":progress["correlation"]}))
    .map_err(invalid)?;
    match ctx.emit(&request) {
        Ok(()) => {
            progress["phase"] = json!("awaiting");
            progress["action"] = json!(id);
            save(ctx, &progress)
        }
        Err(HostError::PermissionDenied) => {
            hand_off(ctx, capsule, progress, "permission denied")
        }
        Err(error) => Err(error),
    }
}

fn hand_off<H: Host>(
    ctx: &mut Context<'_, H>,
    capsule: &SkillCapsule,
    mut progress: Value,
    reason: &str,
) -> Result<(), HostError> {
    let residual = capsule.residual(
        region(&progress)?,
        reason,
        &progress["params"],
        &progress["state"],
    );
    // Params and state may hold non-integers, which the ABI profile excludes.
    let context = json!({"params":residual.params,"state":residual.state}).to_string();
    let request = serde_json::from_value(json!({"id":ctx.next_id()?,
        "correlation_id":progress["correlation"],"capability":residual.op,
        "model":"residual","input":{"instructions":residual.instructions,
            "sourceSkill":residual.source_skill,"region":residual.region,
            "reason":residual.reason,"context":context}}))
    .map_err(invalid)?;
    // A refused model grant still ends the invocation: aborting here would leave
    // it awaiting an outcome that already arrived, ignoring every later invoke.
    progress["phase"] = match ctx.llm(&request) {
        Ok(()) => json!("handed_off"),
        Err(HostError::PermissionDenied) => json!("refused"),
        Err(error) => return Err(error),
    };
    save(ctx, &progress)
}

fn region(progress: &Value) -> Result<usize, HostError> {
    progress["region"]
        .as_u64()
        .map(|n| n as usize)
        .ok_or(HostError::InvalidArgument)
}

fn save<H: Host>(ctx: &mut Context<'_, H>, progress: &Value) -> Result<(), HostError> {
    ctx.write_file(PROGRESS, progress.to_string().as_bytes())
}

/// Capsule numbers are doubles; the ABI carries integers only.
fn profile(value: &Value) -> Option<Value> {
    Some(match value {
        Value::Number(n) => {
            let n = n.as_f64()?;
            (n.fract() == 0.0 && n.abs() <= 9007199254740991.0).then(|| json!(n as i64))?
        }
        Value::Array(a) => Value::Array(a.iter().map(profile).collect::<Option<_>>()?),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| Some((k.clone(), profile(v)?)))
                .collect::<Option<Map<_, _>>>()?,
        ),
        other => other.clone(),
    })
}

fn invalid(_: impl Into<Invalid>) -> HostError {
    HostError::InvalidArgument
}
struct Invalid;
impl From<serde_json::Error> for Invalid {
    fn from(_: serde_json::Error) -> Self {
        Invalid
    }
}
impl From<CapsuleError> for Invalid {
    fn from(_: CapsuleError) -> Self {
        Invalid
    }
}
