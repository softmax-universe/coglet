//! Receiver-owned metadata. Not an execution, disclosure or provider-result lease.
use super::*;
use crate::{
    SurfaceSession,
    browser_work::{BrowserReportReceipt, ReportReceiptData},
};
use coglet_types::browser_work::{BrowserBinding, INTENT_PIN, SUMMARY};

impl BrowserReportReceipt {
    /// Local diagnostic only, including reports with zero admitted operations.
    /// None denotes a historical WAL written before terminal metadata existed.
    pub fn terminal(&self) -> Option<&crate::BrowserTerminal> {
        self.0.terminal.as_ref()
    }
}

impl RuntimeService {
    /// Historical metadata lookup only; never requeues a report after recovery.
    pub fn browser_report_receipt(&self, request: &str) -> Result<BrowserReportReceipt> {
        self.state
            .browser_custody
            .reports
            .get(request)
            .cloned()
            .map(BrowserReportReceipt)
            .ok_or_else(|| "unavailable: browser report receiver acknowledgement missing".into())
    }

    /// Trusted-local ordinary report delivery. The original runtime-stamped
    /// intent.request dispatch, not the incoming payload, supplies action identity,
    /// correlation and arguments digest. Queue/lease/highwater/ack share ONE WAL
    /// commit. This is runtime queue admission, NOT Face consumption/provider ack.
    pub fn admit_browser_report(
        &mut self,
        session: &SurfaceSession,
        event: &Value,
        now: u64,
    ) -> Result<BrowserReportReceipt> {
        let report = &event["payload"];
        let id = report["request"].as_str().ok_or("invalid report request")?;
        let event_sha256 = digest(&cbor(event)?);
        if let Some(old) = self.state.browser_custody.reports.get(id) {
            return if old.event_sha256 == event_sha256 {
                Ok(BrowserReportReceipt(old.clone())) // metadata only, even after restart
            } else {
                Err("conflict: original browser report event differs".into())
            };
        }
        self.require_managed_running()?;
        if !cfg!(feature = "private-ownership-foundation") || self.code_pending() {
            return Err("unavailable: protected report receiver not ready".into());
        }
        let original = self
            .state
            .dispatches
            .get(id)
            .ok_or("unavailable: original request dispatch missing")?;
        let origin = original
            .browser_origin
            .as_ref()
            .ok_or("unavailable: original browser binding missing")?;
        if original.stopped
            || self.state.browser_custody.retired_reports.contains(id)
            || self.surface_epoch(&origin.speech_source) != origin.speech_epoch
            || self.surface_epoch(session.surface()) != origin.router_epoch
        {
            return Err("permission_denied: original browser origin retired".into());
        }
        let action = &original.intent;
        let request = &action["args"];
        let owner = self.state.runtime.manifest["id"]
            .as_str()
            .ok_or("missing receiver owner")?;
        let config = self
            .state
            .runtime
            .files
            .files()
            .get("/code/face/work.json")
            .ok_or("unavailable: Face work configuration missing")?;
        let config: Value =
            serde_json::from_slice(&hex::decode(config).map_err(|_| "invalid work configuration")?)
                .map_err(|_| "invalid work configuration")?;
        let binding: BrowserBinding = serde_json::from_value(config["browser"].clone())
            .map_err(|_| "unavailable: browser binding missing")?;
        let tuple_fields = [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ];
        if !binding.valid()
            || binding != origin.binding
            || digest(self.state.runtime.files.files()["/code/face/work.json"].as_bytes())
                != origin.config_sha256
            || config["catalog_sha256"] != INTENT_PIN
            || config["router_source"] != session.surface()
            || original.surface != session.surface()
            || event["source"] != session.surface()
            || event["kind"] != "intent.report"
            || action["id"] != id
            || action["coglet"] != owner
            || action["capability"] != "intent.request"
            || action["correlation_id"] != event["correlation_id"]
            || request["request"] != id
            || request["owner"] != owner
            || request["executor"] != binding.browser_executor
            || request["kind"] != "do"
            || request["app"] != "browser"
            || request["deadline"].as_u64().is_none_or(|d| now >= d)
            || tuple_fields.iter().any(|k| request[k] != report[k])
            || self.catalog.operation_pin("intent.report") != Some(INTENT_PIN)
            || !matches!(
                report["status"].as_str(),
                Some("succeeded" | "failed" | "cancelled" | "needs_help")
            )
            || (report["status"] == "succeeded"
                && (report["summary"] != SUMMARY || report.get("error").is_some()))
            || (report["status"] != "succeeded" && report["summary"] != "")
        {
            return Err("permission_denied: browser report original dispatch mismatch".into());
        }
        if self.state.browser_custody.reports.len() >= 128 {
            return Err("resource_exhausted: browser report receiver ledger full".into());
        }
        let (_, revision, code_generation) = self.managed_patch_basis()?;
        let code = self
            .state
            .runtime
            .files
            .files()
            .get("/code/bin/step.wasm")
            .ok_or("missing receiver code")?;
        let receipt = ReportReceiptData {
            terminal: self
                .state
                .browser_custody
                .terminal_failures
                .get(id)
                .cloned()
                .or_else(|| {
                    crate::BrowserTerminal::from_status(
                        report["status"].as_str().unwrap_or("failed"),
                        &report["error"],
                        None,
                    )
                }),
            tuple: tuple_fields
                .into_iter()
                .map(|k| (k.to_owned(), request[k].clone()))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            request_digest: digest(&cbor(request)?),
            request_action: id.to_owned(),
            correlation: action["correlation_id"]
                .as_str()
                .ok_or("missing original correlation")?
                .to_owned(),
            report_sha256: digest(&cbor(report)?),
            event_sha256,
            source: session.surface().to_owned(),
            grant_epoch: session.grant_epoch(),
            receiver: owner.to_owned(),
            receiver_revision: revision,
            receiver_code_generation: code_generation,
            receiver_wasm_sha256: digest(&hex::decode(code).map_err(|_| "invalid receiver code")?),
            binding,
        };
        self.record_surface_event_joined(session, event, now, |next| {
            if !next.router.entries().any(|(_, e)| e == event) {
                return Err("permission_denied: report was not queued".into());
            }
            next.browser_custody.reports.insert(id.to_owned(), receipt);
            Ok(())
        })?;
        self.browser_report_receipt(id)
    }
}
