//! Original Face request binding and synchronous publication retirement.
use super::*;
use crate::browser_work::BrowserOriginPin;
use coglet_types::browser_work::BrowserBinding;
impl RuntimeService {
    /// Current exact original Face publication fence. The installed owner holds
    /// this runtime mutex through the Store/executor effect poll, so native
    /// lifecycle admission cannot race a later keep past its retired origin.
    /// This is neither private execution consent nor provider disclosure.
    pub fn check_browser_origin_work(
        &self,
        router: &SurfaceSession,
        request: &str,
        now: u64,
    ) -> Result<()> {
        self.require_managed_running()?;
        self.supervised_clock_mapping()?;
        let original = self
            .state
            .dispatches
            .get(request)
            .ok_or("unavailable: original browser request missing")?;
        let origin = original
            .browser_origin
            .as_ref()
            .ok_or("unavailable: original browser pin missing")?;
        if self.code_pending()
            || original.stopped
            || self.state.browser_custody.retired_reports.contains(request)
            || self.surface_epoch(&origin.speech_source) != origin.speech_epoch
            || self.surface_epoch(router.surface()) != origin.router_epoch
            || original.surface != router.surface()
            || original.intent["args"]["deadline"]
                .as_u64()
                .is_none_or(|d| now >= d)
            || self.browser_origin_pin(router, &original.intent)?.as_ref() != Some(origin)
        {
            return Err("permission_denied: original browser work retired".into());
        }
        router.check_transport_authority()?;
        router.authorize(
            self.state.runtime.manifest["id"]
                .as_str()
                .ok_or("missing owner")?,
            "intent.report",
            "event",
            now,
        )?;
        Ok(())
    }

    /// Retire the authenticated original before forwarding its ordinary cancel.
    pub fn fence_original_browser_publication(
        &mut self,
        router: &SurfaceSession,
        request: &str,
    ) -> Result<()> {
        let original = self
            .state
            .dispatches
            .get(request)
            .ok_or("permission_denied")?;
        if original.surface != router.surface() || original.browser_origin.is_none() {
            return Err("permission_denied".into());
        }
        let mut next = self.state.clone();
        Self::fence_browser_origins(&mut next, router.surface(), |args| {
            args["request"] == request
        });
        self.commit_dispatch(next)
    }

    fn browser_origin_call_key(args: &Value) -> String {
        digest(&crate::cbor(&json!([args["turn"], args["call"], args["epoch"]])).unwrap())
    }

    pub(in crate::execution) fn fence_browser_restart_attempt(next: &mut ServiceState) -> bool {
        let source = next
            .runtime
            .files
            .files()
            .get("/code/face/work.json")
            .and_then(|s| hex::decode(s).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|c| c["speech_source"].as_str().map(str::to_owned));
        source.is_some_and(|source| Self::fence_browser_origins(next, &source, |_| true))
    }

    /// Reconciliation must retire newly emitted requests before installing any
    /// dispatchable successor. The original journal/actions remain immutable.
    pub(in crate::execution) fn retire_browser_attempt_outputs(next: &mut ServiceState) {
        for (id, action) in &next.runtime.pending_actions {
            if action["capability"] == "intent.request"
                && action["args"]["kind"] == "do"
                && next
                    .browser_custody
                    .retired_origin_attempt_calls
                    .contains(&Self::browser_origin_call_key(&action["args"]))
            {
                next.browser_custody.retired_reports.insert(id.clone());
            }
        }
        next.browser_custody.retired_origin_attempt_calls.clear();
    }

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
            // A first request may not exist yet: detached execution owns the
            // immutable work_intent input, not a pending action. Persist only
            // matching call metadata now, without admitting the lifecycle event
            // or consuming its source sequence. Repeated events cannot grow the
            // set beyond the sole unresolved attempt's input batch.
            if let Some(attempt) = &next.runtime.unresolved_attempt {
                for event in attempt["events"].as_array().into_iter().flatten() {
                    if event["source"] == config.as_ref().unwrap()["speech_source"]
                        && event["kind"] == "speech.work_intent"
                        && event["payload"]["name"] == "face.do"
                        && matches(&event["payload"])
                    {
                        next.browser_custody
                            .retired_origin_attempt_calls
                            .insert(Self::browser_origin_call_key(&event["payload"]));
                    }
                }
            }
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
        !ids.is_empty() || !next.browser_custody.retired_origin_attempt_calls.is_empty()
    }
}
