//! Validation of durable dispatch metadata during recovery.
use super::*;

impl RuntimeService {
    pub(in crate::execution) fn validate_dispatches(
        state: &ServiceState,
        catalog: &TrustedExtensionCatalog,
    ) -> Result<()> {
        let custody = &state.browser_custody;
        if !custody.contained
            && (!custody.work.is_empty()
                || custody.pin.is_some()
                || custody.config_sha256.is_some())
        {
            return Err("invalid recovered browser containment".into());
        }
        if custody.contained {
            let pin = custody
                .pin
                .as_ref()
                .ok_or("missing recovered browser pin")?;
            if !pin.binding.valid()
                || pin.delegation_generation == 0
                || custody
                    .config_sha256
                    .as_ref()
                    .is_none_or(|v| !coglet_types::browser_work::hex(v, 64))
                || custody.work.len() > 128
            {
                return Err("invalid recovered browser pin".into());
            }
            let mut operations = std::collections::BTreeSet::new();
            for (request, w) in &custody.work {
                catalog.check("intent.assign", "event", false, &w.request)?;
                let url = w.request["text"]
                    .as_str()
                    .and_then(coglet_types::browser_work::command_url)
                    .ok_or("invalid recovered browser vocabulary")?;
                if w.registration != *pin
                    || w.config.binding != pin.binding
                    || w.request["request"] != *request
                    || w.request_digest != digest(&cbor(&w.request)?)
                    || w.request["owner"] != w.config.owner
                    || w.request["executor"] != pin.binding.browser_executor
                    || w.request["kind"] != "do"
                    || w.request["app"] != "browser"
                    || !w.config.permits(url)
                    || w.router_epoch == 0
                    || w.browser_epoch == 0
                    || w.request["deadline"]
                        .as_u64()
                        .is_none_or(|d| d <= w.admitted_at)
                    || (w.keep.is_some() && w.open.is_none())
                {
                    return Err("invalid recovered browser admission".into());
                }
                validate("correlation-id", &json!(w.correlation))?;
                for (id, op) in [
                    (w.open.as_ref(), "browser.open"),
                    (w.keep.as_ref(), "browser.keep"),
                ] {
                    if let Some(id) = id {
                        let d = state
                            .dispatches
                            .get(id)
                            .ok_or("missing recovered browser operation")?;
                        if !operations.insert(id)
                            || d.operation() != op
                            || d.intent["correlation_id"] != w.correlation
                            || d.browser_work.as_ref().is_none_or(|original| {
                                original.request_digest != w.request_digest
                                    || original.request != w.request
                                    || original.registration != w.registration
                            })
                        {
                            return Err("invalid recovered browser operation join".into());
                        }
                    }
                }
            }
        }
        for surface in state.surface_sequences.keys() {
            validate("surface-id", &json!(surface))?;
        }
        for (surface, epoch) in &state.surface_epochs {
            validate("surface-id", &json!(surface))?;
            if *epoch == 0 {
                return Err("invalid recovered surface epoch".into());
            }
        }
        for (id, dispatch) in &state.dispatches {
            dispatch.validate(id, &state.runtime, catalog)?;
        }
        #[cfg(feature = "device")]
        Self::validate_receiver_actions(state, catalog)?;
        Ok(())
    }
}
