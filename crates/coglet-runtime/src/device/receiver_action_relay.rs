//! Durable incoming-action outcome relay on the already enrolled pinned Session.
use super::*;

impl DeviceHandler {
    /// Relay at most one retained outcome per target. Invoke while serving the
    /// enrolled device Session (both current and legacy listener bridges use it).
    /// Unknown delivery keeps the original offset/event; only an exact cursor
    /// acknowledgement retires the outbox item. Never an action re-dispatch.
    pub async fn relay_action_outcomes_once(
        &self,
        session: &coglet_proto::transport::Session,
    ) -> Result<usize> {
        if session.local() != self.inner.config.device || session.peer() != self.inner.config.hub {
            return Err("permission_denied".into());
        }
        let mut sent = 0;
        for coglet in self.inner.config.targets.keys() {
            let handler = self.clone();
            let target = coglet.clone();
            let candidate = tokio::task::spawn_blocking(move || -> Result<_> {
                let Some(setup) = handler.original_setup(&target)? else {
                    return Ok(None);
                };
                let service = handler.open_service(&target, &setup)?;
                service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .expire_receiver_actions()?;
                let batch = service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .receiver_action_event_batch();
                Ok(batch.map(|batch| (service, batch)))
            })
            .await
            .map_err(|_| "unavailable")??;
            let Some((service, (offset, events))) = candidate else {
                continue;
            };
            let correlation = crate::digest(&crate::cbor(&json!([
                "incoming-action-outcome",
                coglet,
                offset
            ]))?)[..32]
                .to_owned();
            let request = json!({"method":"hub.events","target":coglet,"correlation_id":correlation,
                "timeout_ms":5000,"params":{"offset":offset,"events":events}});
            let reply = session.request(request).await.map_err(|_| "unavailable")?;
            if reply["type"] != "reply"
                || reply["correlation_id"] != correlation
                || reply["result"]["next_offset"].as_u64() != Some((offset + events.len()) as u64)
            {
                return Err("unavailable".into());
            }
            tokio::task::spawn_blocking(move || {
                service
                    .lock()
                    .map_err(|_| "unavailable")?
                    .receiver_action_event_ack(offset, &events)
            })
            .await
            .map_err(|_| "unavailable")??;
            sent += 1;
        }
        Ok(sent)
    }
}
