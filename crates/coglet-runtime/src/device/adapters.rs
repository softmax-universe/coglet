//! Local adapter startup and listener binding.
use super::*;

impl DeviceHandler {
    pub(super) fn start_adapter(&self, coglet: &str) {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
        {
            let selected = self.inner.adapters.get(coglet);
            let Some(adapter) =
                selected
                    .map(|(adapter, _)| adapter)
                    .or(self.inner.config.adapter.as_ref())
            else {
                return;
            };
            if adapter.coglet != coglet {
                return;
            }
            // The finite installed browser owner must retain the ACTUAL session
            // for the Store's per-effect and receiver-ack joins. Never launch a
            // second hidden browser pump/independent session for this opt-in.
            if self
                .inner
                .browser_clock_binding
                .as_ref()
                .is_some_and(|b| b.browser_executor == coglet)
                || self.inner.browser_original_owner.as_deref() == Some(coglet)
                || self.inner.entry_authorities.contains_key(coglet)
            {
                return;
            }
            // With a producer profile an ungated adapter would bypass output
            // custody: refuse to start it rather than expose it.
            let gate = self.inner.gates.get(coglet).cloned();
            if self.inner.config.profile.is_some() && gate.is_none() {
                eprintln!("cogletd adapter listener: no output gate for target; not started");
                return;
            }
            let Ok(mut started) = self.inner.adapter_started.lock() else {
                return;
            };
            if !started.insert(coglet.to_owned()) {
                return;
            }
            let Some(service) = self.share_service(coglet) else {
                started.remove(coglet);
                return;
            };
            // Explicit browser streams return above. Their signed managed state
            // and exact common epoch are checked by attach_browser_work_stream.
            // Every launch path (including identical install receipt replay)
            // obeys the durable recovery fence. Listener construction can
            // retain a missing clock, but cannot authorize fault recovery.
            if service
                .lock()
                .map(|locked| locked.managed_status()["state"] == "faulted")
                .unwrap_or(true)
            {
                started.remove(coglet);
                return;
            }
            let binding = selected.map(|(_, binding)| binding.clone());
            let adapter = adapter.clone();
            let _ = std::thread::Builder::new()
                .name("cogletd-adapter".into())
                .spawn(move || {
                    if let Err(error) = bind_adapter(adapter, binding, service, gate) {
                        eprintln!("cogletd adapter listener: {error}");
                    }
                });
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
        let _ = coglet;
    }
}

#[allow(unreachable_code)]
fn bind_adapter(
    adapter: AdapterConfig,
    binding: Option<crate::SurfaceBinding>,
    service: Arc<Mutex<RuntimeService>>,
    gate: Option<Arc<OutputGate>>,
) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        let binding = match binding {
            Some(binding) => binding,
            None => crate::SurfaceBinding::from_config(
                &std::fs::read(&adapter.binding).map_err(|e| e.to_string())?,
            )?,
        };
        let mut server =
            crate::socket::SurfaceListener::bind(&adapter.socket, adapter.uid, binding)?
                .with_service(service)?;
        if let Some(gate) = gate {
            server = server.with_output_gate(gate);
        }
        loop {
            if let Err(error) = server.serve_one() {
                eprintln!("adapter connection: {error}");
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = (adapter, binding, service, gate);
        Err("adapter listener requires a Unix socket transport".into())
    }
}
