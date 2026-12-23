//! Native execution may require complementary, separately authenticated adapters.
//! Aggregate only operations each source can independently authorize (including
//! its own resource requirements). Never combine half-grants for one operation.
//! Dispatch itself still uses the original SurfaceSession's authorization.
use super::*;
use crate::surface::{ExecutionSourceLease, ExecutionSourcePin};
use std::collections::BTreeSet;

impl RuntimeService {
    pub(crate) fn native_observation_deferred(&self) -> bool {
        self.detached_execution && self.state.runtime.unresolved_attempt.is_some()
    }
    pub(crate) fn refresh_execution_source(
        &mut self,
        session: &crate::SurfaceSession,
        now: u64,
    ) -> Result<()> {
        // A superseded connection may still deliver health. It must not evict
        // the successor epoch's independently authenticated live authority.
        if self.surface_epoch(session.surface()) != session.grant_epoch() {
            return Ok(());
        }
        let coglet = self.state.runtime.manifest["id"]
            .as_str()
            .ok_or("manifest id")?;
        let lease = session.execution_source(coglet, now)?;
        self.execution_sources.remove(session.surface());
        if let Some(lease) = lease {
            if self.execution_sources.len() >= 128 {
                return Err("too many execution sources".into());
            }
            self.execution_sources
                .insert(session.surface().into(), lease);
        }
        Ok(())
    }
    pub(crate) fn revoke_execution_source(&mut self, source: &str, epoch: u64) {
        if self
            .execution_sources
            .get(source)
            .is_some_and(|s| s.pin.epoch == epoch)
        {
            self.execution_sources.remove(source);
        }
    }
    /// Revalidate the authority actually reserved, not newly available optional
    /// operations. New authority cannot enter the prepared guest's inputs, while
    /// losing or replacing any original contributor still refuses entry.
    pub(super) fn native_execution_authorized(
        &self,
        now: u64,
        original_grants: &Value,
        original_pins: &[ExecutionSourcePin],
        original_until: u64,
    ) -> Result<bool> {
        if now >= original_until || original_pins.is_empty() {
            return Ok(false);
        }
        let Some((current_grants, _)) = self.native_execution_grants(now)? else {
            return Ok(false);
        };
        for pin in original_pins {
            if self
                .execution_sources
                .get(&pin.surface)
                .is_none_or(|lease| {
                    lease.pin != *pin
                        || !lease.is_live(now)
                        || self.surface_epoch(&pin.surface) != pin.epoch
                })
            {
                return Ok(false);
            }
        }
        for op in original_grants.as_array().ok_or("original grants")? {
            if !current_grants
                .iter()
                .any(|current| Some(current.as_str()) == op.as_str())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(super) fn native_execution_grants(
        &self,
        now: u64,
    ) -> Result<Option<(Vec<String>, Vec<ExecutionSourcePin>)>> {
        let manifest = &self.state.runtime.manifest;
        let coglet = manifest["id"].as_str().ok_or("manifest id")?;
        let sources: Vec<_> = self
            .execution_sources
            .values()
            .filter(|lease| {
                lease.is_live(now)
                    && lease.pin.coglet == coglet
                    && self.surface_epoch(&lease.pin.surface) == lease.pin.epoch
            })
            .collect();
        let work_kind = self
            .current_work_entry()?
            .and_then(|(event, _)| event["payload"]["kind"].as_str().map(str::to_owned));
        let builtin = work_kind.as_deref() == Some("ask")
            && self
                .entry_authority
                .as_ref()
                .is_some_and(|p| p.work_llm_enabled());
        let mut manifest = manifest.clone();
        // Memory Work has no provider effect. Do not require an unrelated LLM
        // lease to enter it, and do not add an LLM grant to its inputs.
        if builtin || matches!(work_kind.as_deref(), Some("remember" | "recall")) {
            manifest["required_capabilities"]
                .as_array_mut()
                .ok_or("required capabilities")?
                .retain(|op| op != "llm.complete");
        }
        // No adapter offers a listed message: this coglet's own grant does.
        let mut messages = Vec::new();
        if let Some(granted) = &self.message_grants {
            for field in ["required_capabilities", "subscriptions"] {
                let names = manifest[field].as_array_mut().ok_or("manifest names")?;
                names.retain(|op| {
                    let listed = op
                        .as_str()
                        .filter(|op| self.state.message_names.contains(*op));
                    if let Some(name) = listed
                        && field == "required_capabilities"
                        && granted.contains(name)
                    {
                        messages.push(name.to_owned());
                    }
                    listed.is_none()
                });
            }
        }
        let mut result = aggregate(&manifest, sources)?;
        if let Some((grants, _)) = &mut result {
            grants.append(&mut messages);
        }
        if builtin && let Some((grants, _)) = &mut result {
            grants.push("llm.complete".into());
        }
        Ok(result)
    }
}

fn aggregate(
    manifest: &Value,
    sources: Vec<&ExecutionSourceLease>,
) -> Result<Option<(Vec<String>, Vec<ExecutionSourcePin>)>> {
    if sources.is_empty() {
        return Ok(None);
    }
    let required: BTreeSet<&str> = manifest["required_capabilities"]
        .as_array()
        .ok_or("required capabilities")?
        .iter()
        .chain(
            manifest["subscriptions"]
                .as_array()
                .ok_or("subscriptions")?
                .iter(),
        )
        .filter_map(Value::as_str)
        .filter(|op| *op != "action.outcome")
        .collect();
    let mut operations = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    let mut resources = BTreeSet::new();
    let mut pins = Vec::new();
    for source in &sources {
        for operation in &source.pin.operations {
            // No arbitrary winner when two adapters offer the same operation.
            if !operations.insert(operation.clone()) {
                if required.contains(operation.as_str()) {
                    return Ok(None);
                }
                ambiguous.insert(operation.clone());
            }
        }
        resources.extend(source.pin.resources.iter().cloned());
    }
    // Optional overlap withholds that operation, not an unrelated complete
    // manifest. Required overlap still refuses scheduling above.
    operations.retain(|op| !ambiguous.contains(op));
    for resource in manifest["exclusive_outputs"]
        .as_array()
        .ok_or("exclusive outputs")?
    {
        if !resources.contains(resource.as_str().ok_or("resource name")?) {
            return Ok(None);
        }
    }
    for op in manifest["required_capabilities"]
        .as_array()
        .ok_or("required capabilities")?
        .iter()
        .chain(
            manifest["subscriptions"]
                .as_array()
                .ok_or("subscriptions")?
                .iter()
                .filter(|op| op.as_str() != Some("action.outcome")),
        )
    {
        if !operations.contains(op.as_str().ok_or("operation name")?) {
            return Ok(None);
        }
    }
    let mut selected = BTreeSet::new();
    let mut covered = BTreeSet::new();
    for source in &sources {
        if source
            .pin
            .operations
            .iter()
            .any(|op| operations.contains(op))
        {
            selected.insert(source.pin.surface.clone());
            covered.extend(source.pin.resources.iter().cloned());
        }
    }
    for resource in manifest["exclusive_outputs"]
        .as_array()
        .ok_or("exclusive outputs")?
    {
        let resource = resource.as_str().ok_or("resource name")?;
        if !covered.contains(resource) {
            let source = sources
                .iter()
                .find(|source| source.pin.resources.contains(resource))
                .ok_or("missing resource source")?;
            selected.insert(source.pin.surface.clone());
            covered.extend(source.pin.resources.iter().cloned());
        }
    }
    for source in &sources {
        if selected.contains(&source.pin.surface) {
            pins.push(source.pin.clone());
        }
    }
    if pins.is_empty() {
        pins.push(sources[0].pin.clone());
    }
    Ok(Some((operations.into_iter().collect(), pins)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lease(source: &str, coglet: &str, ops: &[&str], resources: &[&str]) -> ExecutionSourceLease {
        ExecutionSourceLease {
            live: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            pin: ExecutionSourcePin {
                surface: source.into(),
                coglet: coglet.into(),
                epoch: 1,
                revision: 1,
                operations: ops.iter().map(|s| s.to_string()).collect(),
                resources: resources.iter().map(|s| s.to_string()).collect(),
            },
            #[cfg(unix)]
            native_mcp: None,
            sampled_at: 1,
            until: 100,
            reads: BTreeSet::new(),
        }
    }
    fn service() -> (tempfile::TempDir, RuntimeService, Value) {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        let dir = tempfile::tempdir().unwrap();
        let service = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
        (dir, service, setup)
    }
    #[test]
    fn live_leases_reject_expiry_rollback_wrong_owner_epoch_and_restart() {
        let (dir, mut service, setup) = service();
        let coglet = setup["manifest"]["id"].as_str().unwrap();
        service.state.runtime.manifest = json!({"id":coglet,"required_capabilities":["intent.request"],
            "subscriptions":[],"exclusive_outputs":[]});
        service.state.surface_epochs.insert("router".into(), 1);
        let source = lease("router", coglet, &["intent.request"], &[]);
        service.execution_sources.insert("router".into(), source);
        let original = service.native_execution_grants(1).unwrap().unwrap();
        assert!(service.native_execution_grants(0).unwrap().is_none());
        assert!(service.native_execution_grants(100).unwrap().is_none());
        service
            .execution_sources
            .get_mut("router")
            .unwrap()
            .pin
            .coglet = "other".into();
        assert!(service.native_execution_grants(1).unwrap().is_none());
        service
            .execution_sources
            .get_mut("router")
            .unwrap()
            .pin
            .coglet = coglet.into();
        service.state.surface_epochs.insert("router".into(), 2);
        assert!(service.native_execution_grants(1).unwrap().is_none());
        service
            .execution_sources
            .get_mut("router")
            .unwrap()
            .pin
            .epoch = 2;
        let successor = service.native_execution_grants(1).unwrap().unwrap();
        assert_eq!(original.0, successor.0);
        assert_ne!(
            original.1, successor.1,
            "same operations do not renew original source authority"
        );
        service.revoke_execution_source("router", 1);
        assert!(
            service.native_execution_grants(1).unwrap().is_some(),
            "stale disconnect cannot revoke successor"
        );
        service.revoke_execution_source("router", 2);
        assert!(service.native_execution_grants(1).unwrap().is_none());
        // On-disk runtime state carries no live connection lease.
        drop(service);
        let reopened = RuntimeService::open(&dir.path().join("wal"), &setup, 128).unwrap();
        assert!(reopened.execution_sources.is_empty());
        assert!(reopened.native_execution_grants(1).unwrap().is_none());
    }

    #[test]
    fn prepared_authority_keeps_original_subset_and_contributors() {
        let (_dir, mut service, setup) = service();
        let coglet = setup["manifest"]["id"].as_str().unwrap();
        service.state.runtime.manifest = json!({"id":coglet,
            "required_capabilities":["intent.request"],"subscriptions":[],
            "exclusive_outputs":[]});
        for source in ["router", "optional"] {
            service.state.surface_epochs.insert(source.into(), 1);
        }
        service.execution_sources.insert(
            "router".into(),
            lease("router", coglet, &["intent.request", "speech.stop"], &[]),
        );
        service.execution_sources.insert(
            "optional".into(),
            lease("optional", coglet, &["speech.stop"], &[]),
        );
        let (grants, pins) = service.native_execution_grants(1).unwrap().unwrap();
        let grants = json!(grants);
        assert_eq!(grants, json!(["intent.request"]));
        assert_eq!(pins.len(), 1);
        assert!(
            service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap()
        );
        // Removing the optional duplicate makes speech.stop unambiguous, but
        // must neither cancel the old reservation nor expand its guest inputs.
        service.revoke_execution_source("optional", 1);
        assert_eq!(
            service.native_execution_grants(2).unwrap().unwrap().0,
            vec!["intent.request", "speech.stop"]
        );
        assert!(
            service
                .native_execution_authorized(2, &grants, &pins, 100)
                .unwrap()
        );
        assert_eq!(grants, json!(["intent.request"]));
        // A refresh of the exact contributor cannot extend the old allowance.
        let router = service.execution_sources.get_mut("router").unwrap();
        router.sampled_at = 2;
        router.until = 200;
        assert!(
            service
                .native_execution_authorized(99, &grants, &pins, 100)
                .unwrap()
        );
        assert!(
            !service
                .native_execution_authorized(100, &grants, &pins, 100)
                .unwrap()
        );
        assert!(
            !service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap()
        );
        // Replacing a contributor with equivalent capabilities is not renewal.
        service
            .execution_sources
            .get_mut("router")
            .unwrap()
            .pin
            .revision += 1;
        assert!(
            !service
                .native_execution_authorized(3, &grants, &pins, 100)
                .unwrap()
        );
    }

    #[test]
    fn prepared_authority_refuses_loss_ambiguity_and_disconnected_original() {
        let (_dir, mut service, setup) = service();
        let coglet = setup["manifest"]["id"].as_str().unwrap();
        service.state.runtime.manifest = json!({"id":coglet,
            "required_capabilities":["intent.request"],"subscriptions":[],
            "exclusive_outputs":[]});
        for source in ["router", "optional"] {
            service.state.surface_epochs.insert(source.into(), 1);
        }
        service.execution_sources.insert(
            "router".into(),
            lease("router", coglet, &["intent.request", "speech.stop"], &[]),
        );
        let (grants, pins) = service.native_execution_grants(1).unwrap().unwrap();
        let grants = json!(grants);
        assert!(
            service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap()
        );
        service.execution_sources.insert(
            "optional".into(),
            lease("optional", coglet, &["speech.stop"], &[]),
        );
        assert!(
            !service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap(),
            "new optional ambiguity removes authority in the original inputs"
        );
        service.revoke_execution_source("optional", 1);
        service.execution_sources["router"]
            .live
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            !service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap()
        );
        service.execution_sources.insert(
            "optional".into(),
            lease("optional", coglet, &["intent.request", "speech.stop"], &[]),
        );
        assert!(service.native_execution_grants(1).unwrap().is_some());
        assert!(
            !service
                .native_execution_authorized(1, &grants, &pins, 100)
                .unwrap(),
            "another live source cannot replace the original contributor"
        );
    }

    #[test]
    fn complementary_sources_require_complete_coverage_and_unambiguous_operations() {
        let manifest = json!({"exclusive_outputs":["audio.mic","audio.speaker"],
            "required_capabilities":["speech.work_result","intent.request"],
            "subscriptions":["speech.work_intent","intent.report","action.outcome"]});
        let speech = lease(
            "speech",
            "face",
            &["speech.work_intent", "speech.work_result"],
            &["audio.mic", "audio.speaker"],
        );
        let router = lease("router", "face", &["intent.request", "intent.report"], &[]);
        assert!(aggregate(&manifest, vec![&speech]).unwrap().is_none());
        assert!(aggregate(&manifest, vec![&router]).unwrap().is_none());
        let (_, pins) = aggregate(&manifest, vec![&speech, &router])
            .unwrap()
            .unwrap();
        assert_eq!(pins.len(), 2);
        let duplicate = lease("other", "face", &["intent.request"], &[]);
        assert!(
            aggregate(&manifest, vec![&speech, &router, &duplicate])
                .unwrap()
                .is_none()
        );
        let mut speech_optional = lease(
            "speech",
            "face",
            &["speech.work_intent", "speech.work_result", "speech.stop"],
            &["audio.mic", "audio.speaker"],
        );
        let other_optional = lease("other", "face", &["speech.stop"], &["audio.speaker"]);
        let (ops, pins) = aggregate(&manifest, vec![&speech_optional, &router, &other_optional])
            .unwrap()
            .unwrap();
        assert!(
            !pins.iter().any(|pin| pin.surface == "other"),
            "a non-contributing optional source cannot shorten a reservation"
        );
        assert!(!ops.iter().any(|op| op == "speech.stop"));
        assert!(ops.iter().any(|op| op == "speech.work_result"));
        speech_optional.pin.operations.remove("speech.work_result");
        assert!(
            aggregate(&manifest, vec![&speech_optional, &router, &other_optional])
                .unwrap()
                .is_none()
        );
    }
}
