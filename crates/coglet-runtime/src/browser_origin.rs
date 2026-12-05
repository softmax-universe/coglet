//! Original Face request binding and synchronous publication retirement.
use super::*;
use crate::browser_work::BrowserOriginPin;
use coglet_types::browser_work::BrowserBinding;
impl RuntimeService {
    pub(in crate::execution) fn browser_origin_pin(
        &self,
        session: &SurfaceSession,
        action: &Value,
    ) -> Result<Option<BrowserOriginPin>> {
        if action["capability"] != "intent.request" || action["args"]["kind"] != "do" {
            return Ok(None);
        }
        if action["id"]
            .as_str()
            .is_some_and(|id| self.state.browser_custody.retired_reports.contains(id))
        {
            return Err("permission_denied: original browser request retired".into());
        }
        let encoded = self
            .state
            .runtime
            .files
            .files()
            .get("/code/face/work.json")
            .ok_or("browser origin configuration missing")?;
        let config: Value = serde_json::from_slice(
            &hex::decode(encoded).map_err(|_| "invalid origin configuration")?,
        )
        .map_err(|_| "invalid origin configuration")?;
        let binding: BrowserBinding = serde_json::from_value(config["browser"].clone())
            .map_err(|_| "browser origin binding missing")?;
        let speech_source = config["speech_source"]
            .as_str()
            .ok_or("speech source missing")?
            .to_owned();
        let speech_epoch = self.surface_epoch(&speech_source);
        if !binding.valid()
            || action["args"]["executor"] != binding.browser_executor
            || action["args"]["app"] != "browser"
            || config["router_source"] != session.surface()
            || speech_epoch == 0
        {
            return Err("permission_denied: original browser request binding".into());
        }
        Ok(Some(BrowserOriginPin {
            binding,
            config_sha256: digest(encoded.as_bytes()),
            speech_source,
            speech_epoch,
            router_epoch: session.grant_epoch(),
        }))
    }
    pub(in crate::execution) fn browser_result_request(&self, id: &str) -> Option<String> {
        let a = self
            .state
            .dispatches
            .get(id)
            .map(|d| &d.intent)
            .or_else(|| self.state.runtime.pending_actions.get(id))?;
        if a["capability"] != "speech.work_result" {
            return None;
        }
        self.state
            .dispatches
            .iter()
            .filter(|(_, d)| {
                d.intent["capability"] == "intent.request" && d.intent["args"]["kind"] == "do"
            })
            .map(|(id, d)| (id, &d.intent))
            .chain(
                self.state.runtime.pending_actions.iter().filter(|(_, r)| {
                    r["capability"] == "intent.request" && r["args"]["kind"] == "do"
                }),
            )
            .find(|(_, r)| {
                ["turn", "call", "epoch"]
                    .iter()
                    .all(|k| a["args"][k] == r["args"][k])
            })
            .map(|(id, _)| id.clone())
    }
    /// Lifecycle authority changes retire original publication BEFORE guest cancel.
    /// Keep immutable admission receipts unchanged; missing metadata fails closed.
    pub(in crate::execution) fn fence_browser_origins(
        next: &mut ServiceState,
        source: &str,
        matches: impl Fn(&Value) -> bool,
    ) -> bool {
        let mut ids: Vec<_> = next
            .dispatches
            .iter()
            .filter(|(_, d)| {
                d.browser_origin
                    .as_ref()
                    .is_some_and(|p| p.speech_source == source || d.surface == source)
                    && matches(&d.intent["args"])
            })
            .map(|(id, _)| id.clone())
            .collect();
        let config = next
            .runtime
            .files
            .files()
            .get("/code/face/work.json")
            .and_then(|s| hex::decode(s).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if config
            .as_ref()
            .is_some_and(|c| c["speech_source"] == source || c["router_source"] == source)
        {
            ids.extend(
                next.runtime
                    .pending_actions
                    .iter()
                    .filter(|(_, a)| {
                        a["capability"] == "intent.request"
                            && a["args"]["kind"] == "do"
                            && matches(&a["args"])
                    })
                    .map(|(id, _)| id.clone()),
            );
        }
        for id in &ids {
            if let Some(d) = next.dispatches.get_mut(id) {
                d.stopped = true;
            }
            next.browser_custody.retired_reports.insert(id.clone());
        }
        !ids.is_empty()
    }
}
