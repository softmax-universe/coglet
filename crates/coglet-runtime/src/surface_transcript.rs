//! Trusted-local, default-off export of admitted heard-user turns.
use crate::{Result, device::DeviceHandler};
use coglet_proto::transport::Session;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const KIND: &str = "babybear.transcript_turn";
#[cfg(test)]
#[path = "surface_transcript_tests.rs"]
mod tests;

/// Exact local owner/source and dedicated hub registration. The export target
/// must not be a local execution target (its cursor cannot share action outcomes).
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceTranscriptBinding {
    pub owner: String,
    pub source: String,
    pub target: String,
}

/// Drop to disable new exports and cancel the current bounded send.
pub struct SurfaceTranscriptExport(pub(crate) Arc<TranscriptSink>);
impl Drop for SurfaceTranscriptExport {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
        self.0.cancel.notify_one();
    }
}

pub(crate) struct TranscriptSink {
    binding: SurfaceTranscriptBinding,
    session: Session,
    runtime: tokio::runtime::Handle,
    active: AtomicBool,
    busy: Arc<tokio::sync::Semaphore>,
    cancel: tokio::sync::Notify,
}

impl DeviceHandler {
    /// Opt in only after enrollment, on the existing pinned hub session. This
    /// adds no grants: Surface admission and hub registration authorize both ends.
    /// The owner must already be installed; no remote config can enable this API.
    pub fn bind_surface_transcript_export(
        &self,
        binding: SurfaceTranscriptBinding,
        session: &Session,
    ) -> Result<SurfaceTranscriptExport> {
        if session.local() != self.inner.config.device
            || session.peer() != self.inner.config.hub
            || !binding.source.starts_with("surface:")
            || binding.source.len() > 256
            || binding.target.is_empty()
            || binding.target.len() > 256
            || self.inner.config.targets.contains_key(&binding.target)
        {
            return Err("permission_denied".into());
        }
        self.pin(&binding.owner)?;
        let setup = self.original_setup(&binding.owner)?.ok_or("unavailable")?;
        let service = self.open_service(&binding.owner, &setup)?;
        let mut service = service.lock().map_err(|_| "unavailable")?;
        if service
            .transcript_sink
            .as_ref()
            .is_some_and(|s| s.active.load(Ordering::Acquire))
        {
            return Err("conflict".into());
        }
        let sink = Arc::new(TranscriptSink {
            binding,
            session: session.clone(),
            runtime: tokio::runtime::Handle::try_current().map_err(|_| "unavailable")?,
            active: AtomicBool::new(true),
            busy: Arc::new(tokio::sync::Semaphore::new(1)),
            cancel: tokio::sync::Notify::new(),
        });
        service.transcript_sink = Some(sink.clone());
        Ok(SurfaceTranscriptExport(sink))
    }
}

impl TranscriptSink {
    pub(crate) fn offer(self: &Arc<Self>, owner: &str, event: &Value) {
        if !self.active.load(Ordering::Acquire)
            || owner != self.binding.owner
            || event["source"] != self.binding.source
            || event["kind"] != KIND
        {
            return;
        }
        let Ok(permit) = self.busy.clone().try_acquire_owned() else {
            return;
        };
        let Some(event) = project(event) else { return };
        let sink = self.clone();
        // No channel, backlog, WAL scan, blocking I/O or retry. The permit also
        // bounds tasks scheduled but not yet polled by the executor.
        self.runtime.spawn(async move {
            let _permit = permit;
            if !sink.active.load(Ordering::Acquire) {
                return;
            }
            tokio::select! {
                _ = sink.cancel.notified() => {},
                _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.send(event)) => {},
            }
        });
    }

    async fn send(&self, event: Value) {
        // Discover the dedicated cursor afresh, including after unknown ACKs.
        // This is a payload-free probe, not a retry of any transcript.
        let correlation = event["correlation_id"].clone();
        let request = |offset, events| {
            json!({"method":"hub.events","target":self.binding.target,
            "correlation_id":correlation,"timeout_ms":1000,
            "params":{"offset":offset,"events":events}})
        };
        let Ok(reply) = self.session.request(request(0, json!([]))).await else {
            return;
        };
        let offset = if reply["type"] == "reply" {
            reply["result"]["next_offset"].as_u64()
        } else if reply["error"]["code"] == "conflict" {
            reply["error"]["details"]["expected_offset"].as_u64()
        } else {
            None
        };
        if let Some(offset) = offset {
            if self.active.load(Ordering::Acquire) {
                let _ = self.session.request(request(offset, json!([event]))).await;
            }
        }
    }
}

fn project(event: &Value) -> Option<Value> {
    let p = event.get("payload")?;
    let user = p.get("heard_user")?;
    let text = user.get("text")?.as_str()?;
    if text.trim().is_empty() || text.len() > 16_384 {
        return None;
    }
    let end = user.get("end_ms")?.as_u64()?;
    let alignment = user.get("alignment")?.as_array()?;
    if alignment.len() > 4096 {
        return None;
    }
    let mut clean = Vec::new();
    let (mut last_ms, mut last_utf8) = (0, 0);
    for point in alignment {
        let ms = point.get("end_ms")?.as_u64()?;
        let utf8 = usize::try_from(point.get("utf8_end")?.as_u64()?).ok()?;
        if ms < last_ms || ms > end || utf8 < last_utf8 || !text.is_char_boundary(utf8) {
            return None;
        }
        clean.push(json!({"end_ms":ms,"utf8_end":utf8}));
        (last_ms, last_utf8) = (ms, utf8);
    }
    let mut payload =
        json!({"heard_user":{"text":text,"end_ms":end,"alignment":clean},"heard_reply":null});
    // Fresh objects, never copy unknown/private fields from nested containers.
    for key in ["client_turn_id", "utterance", "device_id"] {
        let value = p.get(key)?.as_str()?;
        if value.is_empty() || value.len() > 256 {
            return None;
        }
        payload[key] = json!(value);
    }
    let mut timing = json!({});
    let epoch = p["timing"]["clock_epoch"].as_str()?;
    if epoch.is_empty() || epoch.len() > 256 {
        return None;
    }
    timing["clock_epoch"] = json!(epoch);
    for key in [
        "mono_start_us",
        "mono_end_us",
        "wall_start_ms",
        "wall_end_ms",
    ] {
        timing[key] = json!(p["timing"][key].as_u64()?);
    }
    if timing["mono_end_us"].as_u64()? < timing["mono_start_us"].as_u64()?
        || timing["wall_end_ms"].as_u64()? < timing["wall_start_ms"].as_u64()?
    {
        return None;
    }
    payload["timing"] = timing;
    Some(
        json!({"source":event["source"],"kind":KIND,"seq":event["seq"],
        "logical_time":event["logical_time"],"correlation_id":event["correlation_id"],"payload":payload}),
    )
}
