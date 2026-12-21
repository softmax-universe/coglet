//! Production incoming action admission. Never hold Authority or the coordinator
//! mutex while waiting for the adapter's authenticated acceptance.
use super::*;

impl DeviceHandler {
    pub(super) async fn receive_action(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
        pin: TargetPin,
    ) -> Result<Value> {
        loop {
            let handler = self.clone();
            let context = context.clone();
            let deadline = context.deadline;
            let request = request.clone();
            let coglet = coglet.clone();
            let pin = pin.clone();
            let accepted = tokio::task::spawn_blocking(move || {
                handler.check_dynamic_target_policy(&coglet)?;
                handler.inner.authority.runtime_boundary_operation(
                    handler.inner.config.hub,
                    handler.inner.config.device,
                    &coglet,
                    &Self::scope(&request),
                    &Self::grant("hub.actions", &coglet, pin.grant_generation),
                    pin.delegation_generation,
                    None,
                    Some(
                        request["correlation_id"]
                            .as_str()
                            .ok_or("invalid_argument")?,
                    ),
                    handler.clock_fn(),
                    |_, recheck| {
                        deadline_gate(&context, recheck)?;
                        if request["params"]["action"]["coglet"] != coglet {
                            return Err("permission_denied".into());
                        }
                        let setup = handler
                            .original_setup(&coglet)?
                            .ok_or("permission_denied")?;
                        let service = handler.open_service(&coglet, &setup)?;
                        handler.attach_action_driver(&coglet, &service)?;
                        let mut locked = service.lock().map_err(|_| "unavailable")?;
                        deadline_gate(&context, recheck)?;
                        // Preserve the expired no-adapter rejection even with no
                        // configured adapter. Live work also obeys the kill switch.
                        if request["params"]["action"]["deadline"]
                            .as_u64()
                            .is_some_and(|deadline| {
                                locked.supervised_now().is_ok_and(|now| deadline > now)
                            })
                        {
                            handler.require_kill_clear()?;
                            let action = &request["params"]["action"];
                            if !locked.receiver_contains(
                                request["correlation_id"]
                                    .as_str()
                                    .ok_or("invalid_argument")?,
                            ) && locked
                                .receiver_action_frame_request(
                                    action["id"].as_str().ok_or("invalid_argument")?,
                                )
                                .is_none()
                            {
                                let operation =
                                    action["capability"].as_str().ok_or("invalid_argument")?;
                                let grants = handler.effective_grants(&coglet)?;
                                // Preserve the no-adapter live control: an
                                // entirely unconfigured local effect path is
                                // unavailable, not a new retained action.
                                if handler.inner.config.adapter.is_none()
                                    && !handler.inner.adapters.contains_key(&coglet)
                                    && grants["operations"].as_array().is_none_or(|v| v.is_empty())
                                {
                                    return Err("unavailable".into());
                                }
                                if !grants["operations"]
                                    .as_array()
                                    .is_some_and(|v| v.contains(&json!(operation)))
                                    || locked.catalog.resources(operation).iter().any(|resource| {
                                        !grants["resources"]
                                            .as_array()
                                            .is_some_and(|v| v.contains(&json!(resource)))
                                    })
                                {
                                    return Err("permission_denied".into());
                                }
                            }
                        }
                        let result = locked.receiver_action_admit(
                            &request,
                            (pin.grant_generation, pin.delegation_generation),
                        )?;
                        deadline_gate(&context, recheck)?;
                        Ok(result)
                    },
                )
            })
            .await
            .map_err(|_| "unavailable")??;
            if let Some(accepted) = accepted {
                return Ok(accepted);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("unavailable".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}
