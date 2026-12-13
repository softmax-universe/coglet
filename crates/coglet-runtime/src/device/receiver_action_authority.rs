//! Authority -> coordinator -> output ordering for incoming adapter actions.
use super::*;
use crate::receiver_action_driver::ReceiverActionDriver;
#[cfg(test)]
#[path = "../receiver_action_writer_tests.rs"]
mod tests;

struct Driver {
    handler: std::sync::Weak<Inner>,
    service: std::sync::Weak<Mutex<RuntimeService>>,
    coglet: String,
}

impl DeviceHandler {
    pub(super) fn attach_action_driver(
        &self,
        coglet: &str,
        service: &Arc<Mutex<RuntimeService>>,
    ) -> Result<()> {
        service
            .lock()
            .map_err(|_| "unavailable")?
            .receiver_action_driver = Some(Arc::new(Driver {
            handler: Arc::downgrade(&self.inner),
            service: Arc::downgrade(service),
            coglet: coglet.into(),
        }));
        Ok(())
    }
}

impl Driver {
    fn authorized<T>(
        &self,
        request: &Value,
        generations: (u64, u64),
        apply: impl FnOnce(
            &mut RuntimeService,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> Result<T>,
    ) -> Result<T> {
        let handler = DeviceHandler {
            inner: self.handler.upgrade().ok_or("unavailable")?,
        };
        let pin = handler.pin(&self.coglet)?;
        if generations != (pin.grant_generation, pin.delegation_generation) {
            return Err("permission_denied".into());
        }
        let service = self.service.upgrade().ok_or("unavailable")?;
        handler.inner.authority.runtime_boundary_operation(
            handler.inner.config.hub,
            handler.inner.config.device,
            &self.coglet,
            &DeviceHandler::scope(request),
            &DeviceHandler::grant("hub.actions", &self.coglet, generations.0),
            generations.1,
            None,
            request["correlation_id"].as_str(),
            handler.clock_fn(),
            |_, recheck| {
                recheck()?;
                handler.require_kill_clear()?;
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                recheck()?;
                handler.require_kill_clear()?;
                apply(&mut locked, recheck)
            },
        )
    }
}

impl ReceiverActionDriver for Driver {
    fn next(&self, session: &crate::SurfaceSession, now: u64) -> Result<Option<(String, Vec<u8>)>> {
        let service = self.service.upgrade().ok_or("unavailable")?;
        let requests = service
            .lock()
            .map_err(|_| "unavailable")?
            .receiver_action_requests();
        for (request, generations) in requests {
            let result = self.authorized(&request, generations, |locked, recheck| {
                recheck()?;
                locked.next_receiver_action(
                    session,
                    now,
                    request["correlation_id"]
                        .as_str()
                        .ok_or("invalid_argument")?,
                )
            });
            match result {
                Ok(Some(dispatch)) => return Ok(Some(dispatch)),
                Ok(None) => (),
                Err(error) if error == "permission_denied" => {
                    service
                        .lock()
                        .map_err(|_| "unavailable")?
                        .reject_receiver_action(
                            request["correlation_id"]
                                .as_str()
                                .ok_or("invalid_argument")?,
                            "permission_denied",
                        )?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    fn publish(
        &self,
        session: &crate::SurfaceSession,
        raw: &[u8],
        send: &mut crate::receiver_action_driver::IncomingActionSend<'_>,
    ) -> Result<bool> {
        let envelope: Value = coglet_types::decode_profile(raw)?
            .deserialized()
            .map_err(|e| e.to_string())?;
        if envelope["type"] != "act" {
            return Ok(false);
        }
        let service = self.service.upgrade().ok_or("unavailable")?;
        let original = service
            .lock()
            .map_err(|_| "unavailable")?
            .receiver_action_frame_request(
                envelope["body"]["action"]["id"]
                    .as_str()
                    .ok_or("invalid_argument")?,
            );
        let Some((request, generations)) = original else {
            return Ok(false);
        };
        self.authorized(&request, generations, |locked, recheck| {
            let cutoff = locked.receiver_action_publication(session, raw, &request)?;
            let handler = DeviceHandler {
                inner: self.handler.upgrade().ok_or("unavailable")?,
            };
            // SQL/coordinator custody stabilizes generations, not elapsed time
            // or the independently configured kill file. Check both after the
            // final writer has acquired publication custody, not before waiting.
            send(cutoff, &|| {
                handler.require_kill_clear()?;
                recheck().map(|_| ())
            })
        })?;
        Ok(true)
    }
}
