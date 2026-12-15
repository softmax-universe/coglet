//! Mission report and action publication.
use super::*;

pub(super) fn emit<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    correlation: &str,
    cap: &str,
    v: Value,
) -> Result<()> {
    let id = ctx.next_id()?;
    let deadline = ctx.logical_time.checked_add(1_000_000).ok_or_else(bad)?;
    let action: Action = serde_json::from_value(json!({"id":id,"coglet":c.coglet,
        "capability":cap,"args":v,"deadline":deadline,"correlation_id":correlation}))
    .map_err(|_| bad())?;
    ctx.emit(&action)
}
pub(super) fn report<H: Host>(ctx: &mut Context<'_, H>, c: &Config, m: &Mission) -> Result<()> {
    report_with_ack(ctx, c, m, false)
}

pub(super) fn report_with_ack<H: Host>(
    ctx: &mut Context<'_, H>,
    c: &Config,
    m: &Mission,
    acked: bool,
) -> Result<()> {
    let r = IntentReport {
        mission: m.id.clone(),
        intent: coglet_fast_loop::goal_title(&m.intent),
        status: m.status.clone(),
        concierge_acked: acked && m.status == "working",
        progress: m.progress.clone(),
        question: (m.status == "needs_help")
            .then(|| "Please reconcile the interrupted mission.".into()),
    };
    let payload = serde_json::to_value(r).map_err(|_| bad())?;
    emit(ctx, c, &m.correlation, "intent.report", payload)
}
