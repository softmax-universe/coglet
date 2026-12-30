//! Service construction and pinned WAL admission.

use super::*;
use crate::ContractProfileExt;

impl RuntimeService {
    /// ADR-0014 trusted in-process harness only. Recovery requires explicit
    /// fixture authority again; no daemon, C ABI or artifact enables it.
    pub fn open_echo_fixture(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::echo_fixture();
        Self::open_with_catalog(path, setup, queue_capacity, catalog)
    }

    pub fn open(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        Self::open_with_catalog(
            path,
            setup,
            queue_capacity,
            crate::TrustedExtensionCatalog::without_artifact(crate::ContractProfile::from_setup(
                setup,
            )?),
        )
    }

    /// Explicit host opt-in to volatile working storage. The host must commit
    /// exported frames in its own durable store before effects or input ACKs.
    /// `frames` is a complete WAL stream (None bootstraps); adoption follows the
    /// same setup, historical record and state validation as ordinary recovery.
    /// No path, filesystem WAL, lock, repair or spill file is used.
    pub fn open_disposable(
        frames: Option<std::sync::Arc<[u8]>>,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
    ) -> Result<Self> {
        let store = match frames {
            Some(frames) => DurableStore::adopt_disposable(frames)?,
            None => DurableStore::disposable(),
        };
        Self::open_configured_store(
            Path::new(""),
            setup,
            queue_capacity,
            catalog,
            None,
            None,
            &|| Ok(0),
            Some(store),
            false,
        )
    }

    /// Exact WAL bytes retained since opening or the last `take_store_frames`.
    pub fn export_store_frames(&self, output: impl std::io::Write) -> Result<()> {
        self.store.export_frames(output)
    }

    /// Move exact frames to the host's commit protocol, without another copy.
    /// This is not a durable commit. The host must retain/persist these before
    /// releasing effects and restore its last durable prefix on publication
    /// failure. The complete committed state remains in the runtime.
    pub fn take_store_frames(&mut self) -> Result<Vec<std::sync::Arc<[u8]>>> {
        self.store.take_frames()
    }

    /// Open at `path`, first admitting the state held by any `StateStore`.
    ///
    /// The coordinator's own journal is still the file-backed `DurableStore`
    /// (its locking and WAL format are unchanged), so `source` is consulted,
    /// never replayed: it must be healthy, its journal count must agree with
    /// its records, and a store that already holds committed history must
    /// have none the coordinator would have to re-derive. That means an empty
    /// store or one whose state has no journal records yet. Any other history
    /// is refused rather than re-committed under a state that did not produce
    /// it. A seeded `state` becomes the first WAL frame, so every restore and
    /// admission check then applies to it exactly as it does on reopen.
    pub fn open_with_store(
        source: &dyn StateStore,
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
    ) -> Result<Self> {
        if !source.is_healthy() {
            return Err("state store requires recovery".into());
        }
        if source.records().len() != source.record_count() {
            return Err("state store record count differs from its journal".into());
        }
        if source.record_count() != 0 {
            return Err("state store history must be adopted by reopening its WAL".into());
        }
        if let Some(state) = source.state() {
            let mut wal = DurableStore::open(path)?;
            if wal.state().is_some() {
                return Err("conflict: state store target WAL is not empty".into());
            }
            wal.commit(state, None)?;
        }
        Self::open(path, setup, queue_capacity)
    }
    pub fn open_with_catalog(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
    ) -> Result<Self> {
        Self::open_configured(path, setup, queue_capacity, catalog, None, None, &|| Ok(0))
    }

    /// Open under an immutable trusted-local origin policy before any WAL effects.
    pub fn open_with_gateway_origin(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        Self::open_with_catalog_and_gateway_origin(path, setup, queue_capacity, catalog, policy)
    }

    /// One coordinator/catalog shared with managed adapters and recovery.
    pub(crate) fn open_with_catalog_and_gateway_origin(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        Self::open_configured(path, setup, queue_capacity, catalog, None, policy, &|| {
            Ok(0)
        })
    }

    /// DeviceHandler transfers the still-locked original WAL, never a pathname
    /// preflight followed by a second open. Same policy checks as every constructor.
    #[cfg(feature = "device")]
    #[allow(clippy::too_many_arguments)] // Existing constructor policy plus owned store.
    pub(crate) fn from_pending_store(
        path: &Path,
        store: DurableStore,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
        install: Option<(&Value, &str, &ReceiptScope)>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            install.map(|(identity, id, scope)| (identity, id, Some(scope))),
            policy,
            gate,
            Some(store),
            false,
        )
    }

    #[cfg(feature = "device")]
    pub(crate) fn from_work_retirement_store(
        path: &Path,
        store: DurableStore,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        policy: Option<GatewayOriginPin>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            None,
            policy,
            &|| Ok(0),
            Some(store),
            true,
        )
    }

    /// Construct and pin the stopped identity in the very first state frame.
    /// Failure/expiry before that frame leaves only an empty WAL, never an
    /// unmanaged service whose code could be rebound to a later install.
    #[cfg(all(test, feature = "device"))]
    pub(crate) fn open_for_install(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        install: (&Value, &str, &ReceiptScope),
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        Self::open_for_install_with_catalog(
            path,
            setup,
            queue_capacity,
            catalog,
            install,
            gateway_origin,
            gate,
        )
    }

    #[cfg(feature = "device")]
    pub(crate) fn open_for_install_with_catalog(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: (&Value, &str, &ReceiptScope),
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured(
            path,
            setup,
            queue_capacity,
            catalog,
            Some((install.0, install.1, Some(install.2))),
            gateway_origin,
            gate,
        )
    }

    pub(super) fn open_configured(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: Option<(&Value, &str, Option<&ReceiptScope>)>,
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
    ) -> Result<Self> {
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            install,
            gateway_origin,
            gate,
            None,
            false,
        )
    }
    /// Existing-only read-only recovery for completed historical inspection.
    /// No creation, tail repair, migration, guest execution or normalization write.
    pub fn open_completed(path: &Path, setup: &Value, queue_capacity: usize) -> Result<Self> {
        let catalog = crate::TrustedExtensionCatalog::without_artifact(
            crate::ContractProfile::from_setup(setup)?,
        );
        let store = DurableStore::open_completed(path)?;
        Self::open_configured_store(
            path,
            setup,
            queue_capacity,
            catalog,
            None,
            None,
            &|| Ok(0),
            Some(store),
            false,
        )
    }
    #[allow(clippy::too_many_arguments)] // Retains the existing constructor policy and a pre-opened read-only WAL.
    pub(super) fn open_configured_store(
        path: &Path,
        setup: &Value,
        queue_capacity: usize,
        catalog: crate::TrustedExtensionCatalog,
        install: Option<(&Value, &str, Option<&ReceiptScope>)>,
        gateway_origin: Option<GatewayOriginPin>,
        gate: &dyn Fn() -> Result<u64>,
        existing: Option<DurableStore>,
        preserve_original: bool,
    ) -> Result<Self> {
        let catalog = std::sync::Arc::new(catalog);
        if crate::ContractProfile::from_setup(setup)? != catalog.contract_profile() {
            return Err("setup and catalog contract profiles differ".into());
        }
        if guest_read::selected(&setup["manifest"]) && !cfg!(feature = "native-engine") {
            return Err("guest-read-1.2 requires native-engine support".into());
        }
        let configured = Runtime::from_fixture(setup)?;
        if guest_read::selected(&configured.manifest)
            && (!configured.reads.is_empty()
                || crate::boundary::inbox_shared(&configured.files, configured.contract_profile)?
                    .iter()
                    .any(|message| message["event"]["kind"] == guest_read::REPLY))
        {
            return Err("initial guest read custody must come from the runtime WAL".into());
        }
        if setup.get("checkpoint").is_some() && (install.is_some() || gateway_origin.is_some()) {
            return Err("checkpoint requires a hosted service".into());
        }
        let configured_reads = Self::configured_reads(setup, &catalog)?;
        let store = match existing {
            Some(store) => store,
            None if install.is_none() && gateway_origin.is_none() && catalog.pin().is_none() => {
                DurableStore::open_unpinned_pending(path)?
            }
            None => DurableStore::open_pending(path, true)?,
        };
        if let Some(initial) = store.initial_state() {
            // Expected origin/catalog must have been established in the first
            // committed frame, not adopted from a later bootstrap/normalization.
            let original: ServiceState = historical_scope(
                legacy_version(&initial["runtime"]["manifest"]["version"]),
                || serde_json::from_value(initial.clone()).map_err(|e| e.to_string()),
            )?;
            if original.gateway_origin != gateway_origin
                || original.catalog_pin.as_deref() != catalog.pin()
                || original.contract_profile != catalog.contract_profile()
            {
                return Err(
                    "original WAL origin/catalog/profile pins differ from configuration".into(),
                );
            }
            Self::validate_gateway_origin(&original, std::iter::empty(), gateway_origin.as_ref())?;
            let mut expected_root = configured.initial_setup.as_ref().clone();
            let original_root = original
                .completed_segments
                .first()
                .map(|segment| &segment.initial_setup)
                .unwrap_or(&original.runtime.initial_setup);
            if legacy_version(&original_root["manifest"]["version"]) {
                if hash_upgrade::current_version(&original_root["manifest"]["version"])?
                    != expected_root["manifest"]["version"]
                {
                    return Err("original WAL ABI version mapping differs".into());
                }
                expected_root["manifest"]["version"] = original_root["manifest"]["version"].clone();
            }
            if original_root.as_ref() != &expected_root {
                return Err("original WAL setup differs from configuration".into());
            }
            Self::validate_checkpoint(
                &original,
                store.state().ok_or("missing WAL state")?,
                setup,
                || {
                    let reads = configured_reads.clone();
                    Self::bootstrap(setup, &configured, &catalog, reads, queue_capacity)
                },
            )?;
            if (gateway_origin.is_some() || catalog.pin().is_some())
                && original.managed.is_none()
                && store
                    .state()
                    .is_some_and(|saved| saved["managed"].is_object())
            {
                return Err("original pinned WAL lacks managed bootstrap binding".into());
            }
            if let Some(managed) = &original.managed {
                managed.validate()?;
                let latest: ServiceState = historical_scope(
                    legacy_version(
                        &store.state().ok_or("missing WAL state")?["runtime"]["manifest"]["version"],
                    ),
                    || {
                        serde_json::from_value(store.state().unwrap().clone())
                            .map_err(|e| e.to_string())
                    },
                )?;
                managed.validate_original_binding(
                    latest
                        .managed
                        .as_ref()
                        .ok_or("original managed WAL lost install binding")?,
                )?;
            }
        }
        let fresh = store.state().is_none();
        let mut state: ServiceState = if let Some(saved) = store.state() {
            let saved_state: ServiceState = historical_scope(
                legacy_version(&saved["runtime"]["manifest"]["version"]),
                || serde_json::from_value(saved.clone()).map_err(|e| e.to_string()),
            )?;
            if let Some(managed) = &saved_state.managed {
                managed.validate()?;
                if install.is_some_and(|(identity, _, _)| managed.identity() != identity) {
                    return Err("conflict: managed install identity differs".into());
                }
            } else if install.is_some() {
                return Err("permission_denied: existing unmanaged WAL cannot be rebound".into());
            }
            Self::restore(
                &store,
                &configured.initial_setup,
                saved,
                &catalog,
                &configured_reads,
            )?
        } else {
            Self::bootstrap(
                setup,
                &configured,
                &catalog,
                configured_reads,
                queue_capacity,
            )?
        };
        Self::validate_gateway_origin(&state, store.origins(), gateway_origin.as_ref())?;
        let policy_adopted = state.gateway_origin != gateway_origin;
        state.gateway_origin = gateway_origin.clone();
        // Reconstruct from immutable initial intent order and committed call
        // order, never BTreeMap key order. Upgrade pre-order WALs atomically.
        let mut order = Vec::new();
        for action in setup["initial_actions"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                store
                    .record_heads()
                    .iter()
                    .flat_map(|r| r["actions"].as_array().into_iter().flatten()),
            )
        {
            let id = action["id"]
                .as_str()
                .ok_or("missing ordered action id")?
                .to_owned();
            if order.contains(&id) {
                return Err("duplicate ordered action id".into());
            }
            order.push(id);
        }
        if state
            .runtime
            .pending_actions
            .keys()
            .any(|id| !order.contains(id))
            || state.dispatches.keys().any(|id| !order.contains(id))
            || (!state.dispatch_order.is_empty() && state.dispatch_order != order)
        {
            return Err("durable dispatch call order mismatch".into());
        }
        let mut normalized = policy_adopted && !fresh;
        if state.dispatch_order != order {
            state.dispatch_order = order;
            normalized = true;
        }
        // Restart has no live authenticated leases. Keep source highwaters but
        // never deliver queued old-owner observations into a fresh connection.
        // A retained grant is the exception: its host resumes that same epoch,
        // and expiry and ownership are still checked before delivery.
        let discard: Vec<u64> = state
            .private_events
            .iter()
            .filter(|(_, l)| !l.retained(&state))
            .map(|(ordinal, _)| *ordinal)
            .collect();
        if !discard.is_empty() || !state.heard_pending.is_empty() {
            state.heard_pending.clear();
            for ordinal in &discard {
                state.private_events.remove(ordinal);
            }
            let attempted =
                historical_scope(legacy_version(&state.runtime.manifest["version"]), || {
                    Self::attempted_ordinals(&state)
                })?;
            state.router.retain_ordinals(|ordinal| {
                !discard.contains(&ordinal) || attempted.contains(&ordinal)
            });
            normalized = true;
        }
        // Browser receiver receipts survive restart for metadata reconciliation,
        // never as entry/publication leases. Even an in-process caller retaining
        // the old SurfaceSession must not use it with this new runtime instance.
        for work in state.browser_custody.work.values_mut() {
            if !work.fenced {
                work.fenced = true;
                normalized = true;
            }
        }
        // Origin restart fences work even BEFORE request preparation/report
        // admission. Otherwise a pending request could acquire fresh adapter
        // epochs, or a retained old session could admit its first report.
        if !fresh {
            normalized |= Self::fence_browser_restart_attempt(&mut state);
        }
        let retired_origins: Vec<_> = state
            .runtime
            .pending_actions
            .iter()
            .filter(|(_, a)| a["capability"] == "intent.request" && a["args"]["kind"] == "do")
            .map(|(id, _)| id.clone())
            .chain(
                state
                    .dispatches
                    .iter()
                    .filter(|(_, d)| {
                        d.browser_origin.is_some()
                            || (d.intent["capability"] == "intent.request"
                                && d.intent["args"]["kind"] == "do")
                    })
                    .map(|(id, _)| id.clone()),
            )
            .collect();
        for id in retired_origins.into_iter().filter(|_| !fresh) {
            if let Some(d) = state.dispatches.get_mut(&id)
                && !d.stopped
            {
                d.stopped = true;
                normalized = true;
            }
            normalized |= state.browser_custody.retired_reports.insert(id);
        }
        // Report admission is not continuing permission to publish the original
        // provider result. A successor runtime may query the tombstone, but must
        // never dispatch even an already-journaled speech.work_result for it.
        for request in state.browser_custody.reports.keys() {
            normalized |= state
                .browser_custody
                .retired_reports
                .insert(request.clone());
        }
        let mut service = Self {
            task_scope: None,
            #[cfg(feature = "device")]
            transcript_export: Default::default(),
            surface_commit_gate: Default::default(),
            #[cfg(any(feature = "native-engine", feature = "device"))]
            recovery_finished: Default::default(),
            pending_surface_purges: Default::default(),
            #[cfg(feature = "device")]
            live_work_admissions: BTreeMap::new(),
            active_work_request: None,
            message_grants: None,
            taint: None,
            #[cfg(feature = "native-engine")]
            calibrated_native_prepare: false,
            #[cfg(feature = "device")]
            receiver_action_driver: None,
            gateway_origin,
            #[cfg(unix)]
            surface_attachments: BTreeMap::new(),
            clock_watch: Default::default(),
            policy_instance: {
                use std::io::Read;
                let mut bytes = [0u8; 32];
                std::fs::File::open("/dev/urandom")
                    .and_then(|mut f| f.read_exact(&mut bytes))
                    .ok()
                    .map(|()| hex::encode(bytes))
            },
            #[cfg(feature = "native-engine")]
            detached_execution: false,
            #[cfg(feature = "native-engine")]
            native_stopping: std::sync::Arc::default(),
            #[cfg(feature = "native-engine")]
            execution_sources: BTreeMap::new(),
            #[cfg(feature = "native-engine")]
            guest_read_live: BTreeMap::new(),
            #[cfg(feature = "native-engine")]
            guest_read_returns: BTreeMap::new(),
            #[cfg(all(test, feature = "native-engine"))]
            test_native_prepared: None,
            #[cfg(feature = "device")]
            manage_executing: false,
            #[cfg(feature = "device")]
            receiver_record_cache: std::sync::Mutex::new(None),
            #[cfg(any(test, feature = "integration-test-support"))]
            test_clock_sample: None,
            #[cfg(any(test, feature = "integration-test-support"))]
            test_wall_sample: None,
            clock_mode: clock::ClockMode::default(),
            state,
            store,
            catalog,
            // Database recovery can reconstruct the immutable normalized root.
            // Do not retain another Runtime (and its decoded file tree) per guest.
            #[cfg(feature = "native-engine")]
            configured_setup: configured.initial_setup,
            #[cfg(feature = "native-engine")]
            native: None,
            #[cfg(feature = "native-engine")]
            entry_authority: None,
            #[cfg(feature = "native-engine")]
            app_guest_fault: native_engine::AppGuestFault::default(),
        };
        // Restore replayed whole records; a served process must not keep them.
        service.store.release_records();
        let upgrading = legacy_version(&service.state.runtime.manifest["version"])
            && service.state.runtime.unresolved_attempt.is_none();
        if preserve_original {
            if fresh || normalized || upgrading {
                return Err(
                    "original Work WAL requires ordinary recovery; retirement refused".into(),
                );
            }
            return Ok(service);
        }
        if !fresh && let Some((identity, operation_id, scope)) = install {
            // This is lookup-only for an existing managed service. Identity,
            // caller scope and cross-method ID conflicts must refuse BEFORE
            // tail repair, not only before the eventual receipt return.
            gate()?;
            service.managed_install_scoped(identity, operation_id, scope)?;
        }
        // All admission/restore checks precede repair, under this SAME file's
        // flock. The read-only completed constructor has no repair to finish.
        service.store.finish_recovery()?;
        if fresh && let Some((identity, operation_id, scope)) = install {
            // Even legacy hash migration must not precede the complete managed
            // bootstrap. The first durable frame owns the original install.
            gate()?;
            historical_scope(
                legacy_version(&service.state.runtime.manifest["version"]),
                || service.managed_install_scoped(identity, operation_id, scope),
            )?;
        }
        service.upgrade_hash_if_ready()?;
        if normalized && !upgrading {
            service.store.commit(
                &serde_json::to_value(&service.state).map_err(|e| e.to_string())?,
                None,
            )?;
        }
        // Existing-install admission is final before repair. A caller's reply
        // deadline must not retroactively turn admitted recovery into refusal.
        if install.is_none() && fresh {
            service.store.commit(
                &serde_json::to_value(&service.state).map_err(|e| e.to_string())?,
                None,
            )?;
        }
        #[cfg(feature = "native-engine")]
        if !fresh {
            service.terminalize_reopened_guest_reads()?;
        }
        #[cfg(feature = "device")]
        if !fresh {
            service.fence_reopened_receiver_actions()?;
        }
        Ok(service)
    }

    /// The state a setup starts from, before anything has run.
    pub(super) fn bootstrap(
        setup: &Value,
        configured: &Runtime,
        catalog: &TrustedExtensionCatalog,
        supervisor_reads: BTreeMap<String, supervisor_reads::SupervisorReadRecord>,
        queue_capacity: usize,
    ) -> Result<ServiceState> {
        let mut state = ServiceState {
            work_admissions: BTreeMap::new(),
            work_origins: BTreeMap::new(),
            work_attempt_origin: None,
            work_retirements: BTreeMap::new(),
            browser_custody: Default::default(),
            gateway_origin: None,
            #[cfg(feature = "device")]
            receiver: receiver::ReceiverState::default(),
            managed: None,
            catalog_pin: catalog.pin().map(str::to_owned),
            contract_profile: catalog.contract_profile(),
            supervisor_reads,
            guest_read_attempts: BTreeMap::new(),
            guest_read_preparations: BTreeMap::new(),
            runtime: configured.clone(),
            router: Router::with_contract_profile(queue_capacity, catalog.contract_profile())?,
            mail_router: None,
            completed_segments: Vec::new(),
            checkpoint: None,
            clock_anchor: None,
            dispatch_order: Vec::new(),
            message_names: Default::default(),
            dispatches: BTreeMap::new(),
            surface_epochs: BTreeMap::new(),
            retained_grants: BTreeMap::new(),
            staged_boundary: None,
            staged_heard_provenance: BTreeMap::new(),
            private_file_provenance: BTreeMap::new(),
            private_step_provenance: BTreeMap::new(),
            fenced_staged_prefix: None,
            surface_sequences: BTreeMap::new(),
            private_events: BTreeMap::new(),
            speech_temporal: speech_temporal::SpeechTemporal::default(),
            heard_pending: BTreeMap::new(),
            private_bindings: BTreeMap::new(),
            #[cfg(feature = "private-ownership-foundation")]
            private_ingress_receipts: BTreeMap::new(),
        };
        if Self::adopt_checkpoint(&mut state, setup, catalog)? {
            return Ok(state);
        }
        let messages = crate::boundary::inbox_shared(&state.runtime.files, state.contract_profile)?;
        for index in &state.runtime.inbox_wakes {
            let message = &messages[*index as usize];
            let seq = state.runtime.next_source_seq;
            state.runtime.next_source_seq =
                seq.checked_add(1).ok_or("source sequence exhausted")?;
            state.router.enqueue(json!({"source":state.runtime.manifest["id"],"kind":"runtime.inbox",
                "seq":seq,"logical_time":state.runtime.time,"payload":{"index":index,"id":message["id"]},
                "correlation_id":message["event"]["correlation_id"]}))?;
        }
        Ok(state)
    }
}
