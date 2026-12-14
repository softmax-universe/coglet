//! Durable router-managed lifecycle. The caller verifies signed authority and
//! local grants; this module owns the serialized runtime/WAL boundary only.
use super::*;

#[path = "../code_update.rs"]
mod code_update;
#[path = "../policy_emergency.rs"]
mod policy_emergency;
pub(crate) use code_update::CodeRevision;
use policy_emergency::EmergencyRecord;

#[path = "../policy_state.rs"]
mod policy_state;

#[cfg(feature = "private-ownership-foundation")]
#[path = "../private_binding.rs"]
mod private_binding;
#[cfg(feature = "private-ownership-foundation")]
pub(crate) use private_binding::PrivateBinding;
#[cfg(feature = "private-ownership-foundation")]
pub use private_binding::{PrivateState, PrivateStatus};

/// Retained start/stop receipts. Entries are never evicted.
const OPERATION_LEDGER: usize = 4096;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManagedState {
    #[serde(default)]
    emergency: Option<EmergencyRecord>,
    #[serde(default)]
    policy: Option<policy_state::PolicyState>,
    identity: Value,
    install_receipt: Value,
    live_commit: Value,
    running: bool,
    #[serde(default)]
    pub(super) paused: bool,
    /// Persisted before SQL push admission: no next-step pinning until the
    /// authority-serialized recovery driver has drained admitted code work.
    #[serde(default)]
    code_pending: bool,
    #[serde(default)]
    recovery: Option<StartRecovery>,
    #[serde(default)]
    recovery_fault: Option<Value>,
    // Unknown attempts cannot be changed to fabricate a cancellation receipt.
    // Retain the stop obligation until authoritative reconciliation permits it.
    cancellation_pending: bool,
    stopped_at: u64,
    #[serde(default)]
    operations: BTreeMap<String, OperationReceipt>,
    /// Original actor/ticket/method of the install admission. Absent only for
    /// receipts written without scope; those are never readable via hub.receipt.
    #[serde(default)]
    install_scope: Option<ReceiptScope>,
}

/// Original authenticated scope of an admitted lifecycle operation, persisted
/// in the same frame as the receipt it protects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiptScope {
    pub(crate) actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ticket: Option<String>,
    pub(crate) method: String,
}

type Operation<'a> = (&'a str, &'a str, &'a ReceiptScope);

/// Authority retained atomically with the original running transition.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartRecovery {
    pub(crate) operation_id: String,
    pub(crate) intent: String,
    pub(crate) scope: ReceiptScope,
    pub(crate) grant_generation: u64,
    pub(crate) delegation_generation: u64,
    pub(crate) delegation: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationReceipt {
    intent: String,
    receipt: Value,
    #[serde(default)]
    scope: Option<ReceiptScope>,
}

/// Generation pinned by the install identity: legacy signed Git ref, or the
/// retained root manage.patch. Absent (trusted provisioning) stays zero.
pub(crate) fn identity_generation(identity: &Value) -> u64 {
    identity
        .pointer("/initial/statement/generation")
        .or_else(|| identity.pointer("/patch/generation"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// An install identity from the filesystem-patch conversion: `initial` is the
/// root code tree hash, and the exact signed root patch is retained beside it.
/// Historical Git identities (`initial` is an object) are never rewritten.
pub(crate) fn patch_identity(identity: &Value) -> bool {
    identity.get("initial").is_some_and(Value::is_string)
}

/// Retained original signed patch identity must be internally exact.
fn validate_patch_identity(identity: &Value, live_commit: &Value) -> Result<()> {
    #[cfg(any(feature = "device", test))]
    {
        use coglet_proto::manage_patch::Patch;
        let router = identity
            .get("router")
            .and_then(Value::as_str)
            .ok_or("patch install identity lacks router")?;
        let target = identity
            .get("target")
            .and_then(Value::as_str)
            .ok_or("patch install identity lacks target")?;
        let patch = Patch::from_value(identity.get("patch").cloned().ok_or("missing root patch")?)
            .map_err(|e| e.to_string())?;
        patch.verify(router, target).map_err(|e| e.to_string())?;
        if patch.value().get("base").is_some()
            || identity.get("initial") != Some(live_commit)
            || patch.value().get("revision") != Some(live_commit)
            || !live_commit.as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err("patch install identity differs from its root patch".into());
        }
        Ok(())
    }
    #[cfg(not(any(feature = "device", test)))]
    {
        let _ = (identity, live_commit);
        Err("patch install verification unavailable".into())
    }
}

impl ManagedState {
    pub(super) fn work_install_binding(&self) -> Value {
        json!({"identity":self.identity,"install_receipt":self.install_receipt,"install_scope":self.install_scope})
    }

    pub(super) fn validate_original_binding(&self, latest: &Self) -> Result<()> {
        if self.identity != latest.identity
            || self.install_receipt != latest.install_receipt
            || self.install_scope != latest.install_scope
        {
            return Err("original WAL install binding differs from recovered state".into());
        }
        Ok(())
    }

    pub(super) fn identity(&self) -> &Value {
        &self.identity
    }

    pub(super) fn validate_code_history(&self, segments: &[trace::CompletedSegment]) -> Result<()> {
        let mut commit = self
            .identity
            .get("live_commit")
            .or_else(|| self.identity.pointer("/initial/statement/new"))
            .or_else(|| self.identity.pointer("/update/statement/new"))
            .ok_or("missing install code pin")?;
        let mut generation = identity_generation(&self.identity);
        let mut ids = std::collections::BTreeSet::new();
        let mut router = self
            .identity
            .pointer("/policy_admission/router")
            .or_else(|| self.identity.pointer("/initial/signer"))
            .or_else(|| self.identity.get("router"))
            .and_then(Value::as_str);
        for revision in segments.iter().filter_map(|s| s.code_revision.as_ref()) {
            if revision.patch.is_some() {
                let signer = revision.router.as_deref().ok_or("missing patch router")?;
                if router.is_some_and(|r| r != signer) {
                    return Err("recovered patch router differs from installed authority".into());
                }
                router = Some(signer);
            }
            let next_generation = revision.generation()?;
            if next_generation <= generation || !ids.insert(&revision.operation_id) {
                return Err("recovered code generation/operation did not advance".into());
            }
            let saved = self
                .operations
                .get(&revision.operation_id)
                .ok_or("missing code operation receipt")?;
            if saved.intent != revision.intent
                || saved.scope.as_ref() != Some(&revision.scope)
                || saved.receipt["state"] != "applied"
            {
                return Err("recovered code receipt differs from transition".into());
            }
            generation = next_generation;
            commit = revision.code_pin();
        }
        if commit != &self.live_commit
            || self.operations.iter().any(|(id, op)| {
                op.scope.as_ref().is_some_and(|s| {
                    s.method == "manage.patch"
                        || crate::retired_method::RetiredMethod::parse(&s.method)
                            == Some(crate::retired_method::RetiredMethod::CodePush)
                }) && op.receipt["state"] == "applied"
                    && !ids.contains(id)
            })
        {
            return Err("recovered live code lacks exact transition custody".into());
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.validate_emergency()?;
        if !self.identity.is_object() || (self.running && self.cancellation_pending) {
            return Err("invalid recovered managed lifecycle".into());
        }
        if self.live_commit.as_str().is_some_and(|s| s.len() == 64) {
            let s = self.live_commit.as_str().unwrap();
            if !s
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid recovered code tree".into());
            }
        } else {
            validate("hub-oid", &self.live_commit)?;
        }
        validate("hub-mutation-receipt", &self.install_receipt)?;
        if self.install_receipt["state"] != "applied" || self.install_receipt["step"] != 0 {
            return Err("invalid recovered managed install receipt".into());
        }
        let pin = self
            .identity
            .get("live_commit")
            .or_else(|| self.identity.pointer("/initial/statement/new"))
            .or_else(|| self.identity.pointer("/update/statement/new"));
        if pin != Some(&self.live_commit)
            && !self.operations.values().any(|op| {
                op.scope.as_ref().is_some_and(|s| {
                    s.method == "manage.patch"
                        || crate::retired_method::RetiredMethod::parse(&s.method)
                            == Some(crate::retired_method::RetiredMethod::CodePush)
                }) && op.receipt["state"] == "applied"
            })
        {
            return Err("recovered managed live commit differs from install identity".into());
        }
        for (id, saved) in &self.operations {
            validate("correlation-id", &json!(id))?;
            validate("hub-mutation-receipt", &saved.receipt)?;
            if saved.receipt["operation_id"] != *id
                || saved.intent.len() != 64
                || !saved
                    .intent
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("invalid recovered lifecycle operation receipt".into());
            }
        }
        if self.operations.len() > OPERATION_LEDGER {
            return Err("invalid recovered lifecycle receipt bound".into());
        }
        Ok(())
    }
}

impl RuntimeService {
    pub(crate) fn code_pending(&self) -> bool {
        self.state.managed.as_ref().is_some_and(|m| m.code_pending)
    }

    #[cfg(any(feature = "device", test))]
    pub(crate) fn fence_code(&mut self, pending: bool) -> Result<()> {
        if self.code_pending() == pending {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.managed.as_mut().ok_or("not installed")?.code_pending = pending;
        self.commit_managed(next)
    }
    #[cfg(feature = "device")]
    pub(crate) fn fence_new_code(&mut self, id: &str) -> Result<()> {
        if self
            .state
            .managed
            .as_ref()
            .is_some_and(|m| m.operations.contains_key(id))
        {
            return Ok(());
        }
        self.guard_gateway_successor()?;
        self.fence_code(true)
    }

    /// Immutable verified install metadata, including signed delegation/ref and
    /// caller configuration. Correlation IDs belong to the receipt, not identity.
    pub fn managed_identity(&self) -> Option<&Value> {
        self.state.managed.as_ref().map(|m| &m.identity)
    }

    #[cfg(feature = "native-engine")]
    pub(crate) fn guest_read_installed_revision(&self) -> Result<String> {
        let Some(_managed) = &self.state.managed else {
            // Unmanaged fixtures have no installed revision. Keep their pin
            // distinct from any managed installation with the same executable.
            return Ok(digest(b"unmanaged"));
        };
        #[cfg(any(feature = "device", test))]
        {
            let revision = _managed
                .live_commit
                .as_str()
                .ok_or("missing installed code revision")?;
            let generation = self.managed_code_generation()?;
            Ok(digest(&cbor(&json!([revision, generation]))?))
        }
        #[cfg(not(any(feature = "device", test)))]
        Err("managed code revision unavailable".into())
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_install_receipt(&self) -> Option<&Value> {
        self.state.managed.as_ref().map(|m| &m.install_receipt)
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_contains_lifecycle_operation(&self, id: &str) -> bool {
        self.state.managed.as_ref().is_some_and(|m| {
            m.install_receipt["operation_id"] == id
                || m.operations.contains_key(id)
                // A retained emergency stop ID is reserved before its receipt exists.
                || m.emergency_contains_operation(id)
        })
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_push_conflicts(
        &self,
        id: &str,
        intent: &str,
        scope: &ReceiptScope,
    ) -> bool {
        self.receiver_contains(id)
            || self.state.managed.as_ref().is_some_and(|m| {
                m.install_receipt["operation_id"] == id
                    || m.emergency_id_conflicts(id, intent, scope)
                    || m.operations
                        .get(id)
                        .is_some_and(|r| r.intent != intent || r.scope.as_ref() != Some(scope))
            })
    }

    /// Original code/manifest/private-files configuration, not live private data.
    pub fn managed_setup(&self) -> &Value {
        self.state
            .completed_segments
            .first()
            .map(|s| &s.initial_setup)
            .unwrap_or(&self.state.runtime.initial_setup)
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_code_ref(&self) -> Option<&Value> {
        self.state
            .completed_segments
            .iter()
            .rev()
            .find_map(|s| {
                s.code_revision
                    .as_ref()
                    .map(|r| r.patch.as_ref().unwrap_or(&r.signed_ref))
            })
            .or_else(|| self.managed_identity()?.get("initial"))
    }

    /// Immutable code history snapshot. Device recovery authenticates every
    /// retained artifact off-lock, then compares this exact basis before use.
    /// Private files are deliberately not part of the artifact projection.
    #[cfg(feature = "device")]
    pub(crate) fn managed_code_history(&self) -> Result<Value> {
        Ok(json!({
            "identity": self.managed_identity().ok_or("not installed")?,
            "root": self.managed_setup(),
            "revisions": self.state.completed_segments.iter()
                .filter_map(|s| s.code_revision.as_ref()).collect::<Vec<_>>(),
        }))
    }

    #[cfg(feature = "device")]
    pub(crate) fn managed_verify_code(&self, setup: &Value) -> Result<()> {
        let expected: BTreeMap<String, String> =
            serde_json::from_value(setup["initial_files"].clone())
                .map_err(|_| "permission_denied")?;
        let actual: BTreeMap<_, _> = self
            .state
            .runtime
            .files
            .files()
            .iter()
            .filter(|(p, _)| p.starts_with("/code/"))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        if self.state.runtime.manifest != setup["manifest"] || actual != expected {
            return Err("permission_denied".into());
        }
        Ok(())
    }

    /// Pin an already verified identity and create a stopped service. Repeating
    /// the same identity returns the ORIGINAL receipt, even with a new operation ID.
    /// `live_commit` is explicit, or comes from `initial.statement.new` (the signed
    /// install ref) / `update.statement.new` (trusted provisioning metadata).
    pub fn managed_install(&mut self, identity: &Value, operation_id: &str) -> Result<Value> {
        self.managed_install_scoped(identity, operation_id, None)
    }

    pub(crate) fn managed_install_scoped(
        &mut self,
        identity: &Value,
        operation_id: &str,
        scope: Option<&ReceiptScope>,
    ) -> Result<Value> {
        validate("correlation-id", &json!(operation_id))?;
        #[cfg(feature = "device")]
        if self.receiver_contains(operation_id) {
            return Err("conflict: operation belongs to the manage port".into());
        }
        if let Some(saved) = &self.state.managed {
            // An identical installed identity is not permission to borrow a
            // different caller's receipt or collide with another method's ID.
            if scope.is_some()
                && (scope != saved.install_scope.as_ref()
                    || saved.operations.contains_key(operation_id))
            {
                return Err("conflict: managed install operation scope differs".into());
            }
            return if saved.identity == *identity {
                Ok(saved.install_receipt.clone())
            } else {
                Err("conflict: managed install identity differs".into())
            };
        }
        if !identity.is_object() {
            return Err("managed install identity must be an object".into());
        }
        let live_commit = identity
            .get("live_commit")
            .or_else(|| identity.pointer("/initial/statement/new"))
            .or_else(|| identity.pointer("/update/statement/new"))
            .ok_or("managed install identity requires a signed live commit pin")?
            .clone();
        if patch_identity(identity) {
            validate_patch_identity(identity, &live_commit)?;
        } else {
            validate("hub-oid", &live_commit)?;
        }
        // An existing legacy execution cannot be retroactively called an install.
        if !self.store.records().is_empty()
            || self.state.runtime.unresolved_attempt.is_some()
            || self.state.staged_boundary.is_some()
            || !self.state.router.is_empty()
        {
            return Err("conflict: managed install requires a fresh service".into());
        }
        for (path, bytes) in self.state.runtime.files.files() {
            if path.starts_with("/data/") && (path != "/data/inbox.jsonl" || !bytes.is_empty()) {
                return Err("managed install requires an empty private data namespace".into());
            }
        }
        let receipt = json!({"operation_id":operation_id,"state":"applied","step":0,"error":null});
        validate("hub-mutation-receipt", &receipt)?;
        let mut next = self.state.clone();
        next.managed = Some(ManagedState {
            emergency: None,
            policy: None,
            identity: identity.clone(),
            install_receipt: receipt.clone(),
            live_commit,
            running: false,
            paused: false,
            code_pending: false,
            recovery: None,
            recovery_fault: None,
            cancellation_pending: false,
            stopped_at: 0,
            operations: BTreeMap::new(),
            install_scope: scope.cloned(),
        });
        next.managed
            .as_mut()
            .unwrap()
            .policy_install(&next.runtime)?;
        self.commit_managed(next)?;
        Ok(receipt)
    }
}

#[path = "managed/lifecycle.rs"]
mod lifecycle;
#[cfg(all(test, feature = "device"))]
#[path = "../managed_restart_tests.rs"]
mod restart_tests;

#[cfg(all(test, feature = "device"))]
mod tests {
    use super::*;

    fn scope(start: bool) -> ReceiptScope {
        ReceiptScope {
            actor: "ledger-test".into(),
            ticket: None,
            method: if start { "hub.start" } else { "hub.stop" }.into(),
        }
    }

    fn setup() -> Value {
        fixture("no-effects")
    }

    pub(super) fn fixture(name: &str) -> Value {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|p, _| !p.starts_with("/data/"));
        setup
    }

    fn fill_ledger_to(service: &mut RuntimeService, len: usize) {
        let operations = &mut service.state.managed.as_mut().unwrap().operations;
        for n in 0.. {
            if operations.len() >= len {
                break;
            }
            let id = format!("{n:032x}");
            let receipt = json!({"operation_id":id,"state":"applied","step":0,"error":null});
            operations.insert(
                id,
                OperationReceipt {
                    intent: "b".repeat(64),
                    receipt,
                    scope: None,
                },
            );
        }
        assert_eq!(operations.len(), len);
    }

    #[test]
    fn last_operation_ledger_slot_is_reserved_for_a_recorded_stop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let setup = setup();
        let mut service = RuntimeService::open(&path, &setup, 8).unwrap();
        let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
        service.managed_install(&identity, &"1".repeat(32)).unwrap();

        // The last start that fits leaves exactly the reserved slot.
        fill_ledger_to(&mut service, OPERATION_LEDGER - 2);
        let start_id = "2".repeat(32);
        let start = service
            .managed_operation(&start_id, &"a".repeat(64), true, 0, &scope(true))
            .unwrap();
        assert_eq!(start["state"], "applied");
        assert!(service.managed_running());
        let len = |s: &RuntimeService| s.state.managed.as_ref().unwrap().operations.len();
        assert_eq!(len(&service), OPERATION_LEDGER - 1);

        // The stop takes the reserved slot and is recorded like any other.
        let stop_id = "4".repeat(32);
        let stopped = service
            .managed_operation(&stop_id, &"d".repeat(64), false, 7, &scope(false))
            .unwrap();
        assert_eq!(
            stopped,
            json!({"operation_id":stop_id,"state":"applied","step":0,"error":null})
        );
        assert!(!service.managed_running());
        assert_eq!(len(&service), OPERATION_LEDGER);

        // No start of any kind is admitted any more, so nothing can run again
        // for a replayed stop to reverse. Nothing is evicted.
        let refused = service
            .managed_operation(&"3".repeat(32), &"c".repeat(64), true, 0, &scope(true))
            .unwrap_err();
        assert!(refused.starts_with("resource_exhausted:"), "{refused}");
        let refused = service.managed_start().unwrap_err();
        assert!(refused.starts_with("resource_exhausted:"), "{refused}");
        let refused = service
            .managed_operation(&"6".repeat(32), &"d".repeat(64), false, 8, &scope(false))
            .unwrap_err();
        assert!(refused.starts_with("resource_exhausted:"), "{refused}");
        assert!(!service.managed_running());
        assert_eq!(len(&service), OPERATION_LEDGER);

        // Recorded IDs keep original-receipt and conflict semantics when full,
        // across a real WAL reopen.
        drop(service);
        let mut service = RuntimeService::open(&path, &setup, 8).unwrap();
        assert_eq!(service.managed_status()["state"], "stopped");
        assert_eq!(
            service
                .managed_operation(&stop_id, &"d".repeat(64), false, 9, &scope(false))
                .unwrap(),
            stopped
        );
        assert_eq!(
            service
                .managed_operation(&start_id, &"a".repeat(64), true, 0, &scope(true))
                .unwrap(),
            start
        );
        for (id, intent) in [(&stop_id, "e"), (&start_id, "e"), (&"1".repeat(32), "e")] {
            let conflict = service
                .managed_operation(id, &intent.repeat(64), false, 0, &scope(false))
                .unwrap_err();
            assert!(conflict.starts_with("conflict:"), "{conflict}");
        }
        assert!(!service.managed_running());
    }

    #[test]
    fn start_is_refused_once_only_the_reserved_stop_slot_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let mut service = RuntimeService::open(&path, &setup(), 8).unwrap();
        let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
        service.managed_install(&identity, &"1".repeat(32)).unwrap();
        fill_ledger_to(&mut service, OPERATION_LEDGER - 1);
        for refused in [
            service
                .managed_operation(&"3".repeat(32), &"c".repeat(64), true, 0, &scope(true))
                .unwrap_err(),
            service.managed_start().unwrap_err(),
        ] {
            assert!(refused.starts_with("resource_exhausted:"), "{refused}");
        }
        assert!(!service.managed_running());
        assert_eq!(
            service.state.managed.as_ref().unwrap().operations.len(),
            OPERATION_LEDGER - 1
        );
    }

    #[test]
    fn failed_stop_is_fenced_recorded_and_replayed_as_the_original_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.wal");
        let setup = fixture("action");
        // A one-entry queue makes the stop's cancellation fail under pressure.
        let mut service = RuntimeService::open(&path, &setup, 1).unwrap();
        let identity = json!({"initial":{"statement":{"new":"a".repeat(40)}}});
        service.managed_install(&identity, &"1".repeat(32)).unwrap();
        service
            .managed_operation(&"2".repeat(32), &"a".repeat(64), true, 0, &scope(true))
            .unwrap();
        let event = setup["inputs"]["events"][0].clone();
        service.enqueue(event.clone()).unwrap();
        service
            .run_next(
                &setup["inputs"],
                &mut MockEngine::new(setup["guest_script"].clone()),
            )
            .unwrap()
            .unwrap();
        let mut later = event;
        later["seq"] = json!(later["seq"].as_u64().unwrap() + 1);
        service.enqueue(later).unwrap();

        let stop_id = "4".repeat(32);
        let failed = service
            .managed_operation(&stop_id, &"d".repeat(64), false, 100, &scope(false))
            .unwrap();
        validate("hub-mutation-receipt", &failed).unwrap();
        assert_eq!(failed["operation_id"], stop_id);
        assert_eq!(failed["state"], "failed");
        assert_eq!(failed["step"], Value::Null);
        assert_eq!(failed["error"]["code"], "unavailable");
        assert!(!service.managed_running());

        // The fence and the failed receipt are in the WAL: after a reopen the
        // retry is a replay of the original receipt, and changed intent on
        // the same ID conflicts.
        drop(service);
        let mut service = RuntimeService::open(&path, &setup, 1).unwrap();
        assert_eq!(service.managed_status()["state"], "stopped");
        assert_eq!(
            service.managed_receipt_for(&stop_id, "ledger-test", None),
            Some(("hub.stop".into(), failed.clone()))
        );
        assert_eq!(service.managed_receipt_for(&stop_id, "other", None), None);
        assert_eq!(
            service.managed_receipt_for(&stop_id, "ledger-test", Some("foreign")),
            None
        );
        assert_eq!(
            service
                .managed_operation(&stop_id, &"d".repeat(64), false, 200, &scope(false))
                .unwrap(),
            failed
        );
        let conflict = service
            .managed_operation(&stop_id, &"e".repeat(64), false, 200, &scope(false))
            .unwrap_err();
        assert!(conflict.starts_with("conflict:"), "{conflict}");
        assert!(!service.managed_running());
    }
}
