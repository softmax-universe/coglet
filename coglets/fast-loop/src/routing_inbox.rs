//! Bounded inbox admission for live routing.
use super::*;

impl Router {
    pub(super) fn inbox<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &State,
        events: &[Event],
    ) -> Result<BTreeMap<u64, (Event, u64)>> {
        let wakes: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "runtime.inbox")
            .collect();
        let mut upto = None;
        for wake in &wakes {
            if wake.source != self.0.coglet {
                return Err(InvalidArgument);
            }
            let index = inbox_index(wake).ok_or(InvalidArgument)?;
            upto = Some(upto.map_or(index, |v: u64| v.max(index)));
        }
        let Some(upto) = upto.filter(|n| *n >= s.inbox_cursor) else {
            return Ok(BTreeMap::new());
        };
        let mut staged = BTreeMap::new();
        for (row, offset) in
            coglet_fast_loop::inbox::read_rows(ctx, s.inbox_offset, s.inbox_cursor, upto)?
        {
            let index = row["index"].as_u64().ok_or(InvalidArgument)?;
            let event = &row["event"];
            if event["kind"] == "runtime.action_rejected"
                && event["payload"]["correlation_id"] != event["correlation_id"]
            {
                return Err(InvalidArgument);
            }
            for wake in &wakes {
                if inbox_index(wake) == Some(index)
                    && (wake.payload.get("id").and_then(Cbor::as_text) != row["id"].as_str()
                        || Some(wake.correlation_id.as_str()) != event["correlation_id"].as_str())
                {
                    return Err(InvalidArgument);
                }
            }
            let bytes = coglet_types::encode("common::event", &to_cbor(event.clone())?)
                .map_err(|_| InvalidArgument)?;
            staged.insert(
                index,
                (
                    coglet_types::decode_typed("common::event", &bytes)
                        .map_err(|_| InvalidArgument)?,
                    offset,
                ),
            );
        }
        if staged.len() as u64 != upto - s.inbox_cursor + 1 {
            return Err(InvalidArgument);
        }
        Ok(staged)
    }
    pub(super) fn accept<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        inbox: bool,
    ) -> Result<()> {
        if e.kind == "llm.reply" && inbox && e.source == self.0.llm_sender {
            return self.concierge_reply(ctx, s, e);
        }
        if e.kind == "runtime.timer" && e.source == self.0.coglet {
            return self.concierge_hedge(ctx, s, e);
        }
        let authority = match e.kind.as_str() {
            "memory.snapshot" => match &s.safety.config {
                Some(c) => &c.memory,
                None => return Ok(()),
            },
            "user.request" | "user.steer" | "user.barge_in" | "user.stop_gen" => &self.0.user,
            "world.observation" | "world.surprise" => &self.0.world,
            "slow.start" | "slow.step" | "slow.resume" | "slow.release" | "slow.cancel"
            | "slow.set_aside" => &self.0.slow,
            "body.paused" => &self.0.body,
            "action.outcome" if inbox && e.source == self.0.body => &self.0.body,
            "action.outcome" | "runtime.action_rejected" if inbox && e.source == self.0.coglet => {
                &self.0.coglet
            }
            _ => return Ok(()),
        };
        if &e.source != authority || s.seen.get(authority).is_some_and(|seq| e.seq <= *seq) {
            return Ok(());
        }
        s.seen.insert(authority.clone(), e.seq);
        self.route(ctx, s, e)
    }
}
