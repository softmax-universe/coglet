//! Opt-in trusted-host priority for committed outbox bindings. No wire fields.
//! Attachments and recency are process-local: reattach after reopening, before
//! pumping. Unconfigured gateways retain committed order and recovery behavior.
use crate::{
    Gateway, Result, db,
    think_queue::{self, ThinkQueue, Ticket},
};
use rusqlite::params;
use std::collections::BTreeMap;

/// Trusted scheduling metadata, never parsed from provider input or guest WAL.
#[derive(Clone, Debug)]
pub struct Priority {
    pub score: f64,
    pub rank: u64,
    pub why: String,
}

pub(crate) struct Dispatch {
    pub queue: ThinkQueue,
    // Retain only live/suppressed IDs; durable claimed states prevent resends.
    pub entries: BTreeMap<(String, String), bool>,
}

impl Gateway {
    /// Enable scheduling before attaching requests. Synchronous pump claims one
    /// request at a time, irrespective of configured route slot counts. Replacing
    /// live configuration is refused; this cannot discard queued attachments.
    pub fn configure_think_dispatch(&mut self, config: think_queue::Config) -> Result<()> {
        if self.think_dispatch.is_some() {
            return Err("think dispatch already configured".into());
        }
        if config.routes.keys().any(|r| !self.routes.contains_key(r)) {
            return Err("unsupported think route".into());
        }
        self.think_dispatch = Some(Dispatch {
            queue: ThinkQueue::new(config).map_err(|e| e.to_string())?,
            entries: BTreeMap::new(),
        });
        Ok(())
    }

    /// Attach an exact already-committed binding before pump. At most one active
    /// priority request per coglet (ThinkQueue's bound). Duplicate attachments,
    /// unknown bindings and already claimed requests fail without changing policy.
    /// Below-epsilon entries remain suppressed for this gateway instance, without
    /// budget reservation, claim or provider I/O. This is scheduling, not a grant.
    pub fn attach_think_priority(
        &mut self,
        now_ms: u64,
        coglet: &str,
        id: &str,
        priority: Priority,
    ) -> Result<think_queue::Admission> {
        let raw: Vec<u8> = self
            .conn
            .query_row(
                "SELECT request FROM driver_bindings WHERE coglet=? AND id=?",
                params![coglet, id],
                |r| r.get(0),
            )
            .map_err(db)?;
        if self
            .request_state(coglet, id)?
            .is_some_and(|r| !matches!(r.state, crate::recovery::RequestState::Queued))
        {
            return Err("think request already claimed".into());
        }
        let request = crate::decode_json("llm-request", &raw)?;
        let route = request["model"].as_str().ok_or("model")?.to_owned();
        let dispatch = self
            .think_dispatch
            .as_mut()
            .ok_or("think dispatch not configured")?;
        let key = (coglet.to_owned(), id.to_owned());
        if dispatch.entries.contains_key(&key) {
            return Err("think priority already attached".into());
        }
        if dispatch.entries.len() >= think_queue::MAX_QUEUE {
            return Err("think attachment capacity".into());
        }
        let admitted = dispatch
            .queue
            .submit(
                now_ms,
                think_queue::Request {
                    coglet: coglet.into(),
                    route,
                    score: priority.score,
                    rank: priority.rank,
                    why: priority.why,
                },
            )
            .map_err(|e| e.to_string())?;
        let queued = matches!(admitted, think_queue::Admission::Queued { .. });
        dispatch.entries.insert(key, queued);
        Ok(admitted)
    }

    /// Cancel scheduling only, not a durable provider claim or monetary exposure.
    /// The binding remains suppressed; a second cancellation is a no-op.
    pub fn cancel_think_priority(&mut self, now_ms: u64, coglet: &str, id: &str) -> Result<bool> {
        let Some(d) = &mut self.think_dispatch else {
            return Ok(false);
        };
        let Some(active) = d.entries.get_mut(&(coglet.into(), id.into())) else {
            return Ok(false);
        };
        if !*active {
            return Ok(false);
        }
        d.queue.cancel(now_ms, coglet).map_err(|e| e.to_string())?;
        *active = false;
        Ok(true)
    }

    pub fn think_dispatch_stats(&self) -> Option<think_queue::Stats> {
        self.think_dispatch.as_ref().map(|d| d.queue.stats())
    }

    pub(crate) fn think_suppressed(&self, coglet: &str, id: &str) -> bool {
        self.think_dispatch
            .as_ref()
            .and_then(|d| d.entries.get(&(coglet.into(), id.into())))
            == Some(&false)
    }

    pub(crate) fn finish_think(
        &mut self,
        now_ms: u64,
        coglet: &str,
        id: &str,
        ticket: Option<Ticket>,
        completed: bool,
    ) -> Result<()> {
        if let Some(ticket) = ticket {
            let retryable = match self.request_state(coglet, id) {
                Ok(Some(r)) => matches!(r.state, crate::recovery::RequestState::Queued),
                Ok(None) => false,
                Err(error) => {
                    let d = self.think_dispatch.as_mut().expect("configured ticket");
                    d.queue.cancel(now_ms, coglet).map_err(|e| e.to_string())?;
                    d.entries.remove(&(coglet.into(), id.into()));
                    return Err(error);
                }
            };
            let d = self.think_dispatch.as_mut().expect("configured ticket");
            if retryable {
                d.queue.defer(now_ms, ticket).map_err(|e| e.to_string())?;
                return Ok(());
            }
            if completed {
                d.queue
                    .complete(now_ms, ticket)
                    .map_err(|e| e.to_string())?;
            } else {
                d.queue.cancel(now_ms, coglet).map_err(|e| e.to_string())?;
            }
            d.entries.remove(&(coglet.into(), id.into()));
        }
        Ok(())
    }
}
