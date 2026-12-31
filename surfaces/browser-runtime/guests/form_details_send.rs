//! Track router action outcomes separately from store reply correlation IDs.
use super::*;

pub fn waiting<H: Host>(ctx: &mut Context<'_, H>) -> Result<Vec<String>, HostError> {
    let state: State = json_file(ctx, STATE)?;
    Ok(state
        .pending
        .iter()
        .flat_map(|p| {
            std::iter::once(&p.send)
                .chain(p.queries.iter().filter(|q| !q.done).map(|q| &q.send))
                .filter(|id| !id.is_empty())
                .cloned()
        })
        .collect())
}

pub fn came_back<H: Host>(
    ctx: &mut Context<'_, H>,
    m: &Value,
    outcome: &Value,
    e: &Event,
) -> Result<(), HostError> {
    let mut state: State = json_file(ctx, STATE)?;
    let Some(id) = outcome["id"].as_str().filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    let Some(at) = state
        .pending
        .iter()
        .position(|p| p.send == id || p.queries.iter().any(|q| !q.done && q.send == id))
    else {
        return Ok(());
    };
    let p = &mut state.pending[at];
    let failed = outcome["status"] == "failed";
    if p.send == id {
        p.send.clear();
        if failed {
            say(ctx, m, p, if p.saving { SAVE_FAILED } else { AWAY }, e)?;
            state.close(at, ctx.logical_time);
        }
    } else {
        let q = p
            .queries
            .iter_mut()
            .find(|q| !q.done && q.send == id)
            .unwrap();
        q.send.clear();
        if failed {
            q.done = true;
            q.failed = true;
            q.values.clear();
            if p.queries.iter().all(|q| q.done) {
                if p.queries.iter().all(|q| q.failed) {
                    say(ctx, m, p, AWAY, e)?;
                    state.close(at, ctx.logical_time);
                } else {
                    merged(p);
                    if ready(ctx, m, p, e)? == Ready::Terminal {
                        state.close(at, ctx.logical_time);
                    }
                }
            }
        }
    }
    save(ctx, &state)
}
