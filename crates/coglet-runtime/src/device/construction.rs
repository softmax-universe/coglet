//! Trusted-local construction and startup admission.
use super::*;

impl DeviceHandler {
    /// `authority` must already contain peers, scopes, grants and the current
    /// delegation. This constructor never provisions or accepts a delegation.
    pub fn new(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        Self::new_with_adapters(config, authority, validator, clock, Vec::new())
    }

    /// Construct a handler with opt-in Router 2.3 dynamic target provisioning
    /// (ADR-0054). The policy is validated fail-closed before any target or
    /// recovery task is started.
    pub fn new_with_dynamic_targets(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        dynamic_targets: DynamicTargetPolicy,
    ) -> Result<Self> {
        Self::new_with_adapters_and_dynamic_targets(
            config,
            authority,
            validator,
            clock,
            Vec::new(),
            Some(dynamic_targets),
        )
    }

    pub(crate) fn new_with_adapters_and_dynamic_targets(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        dynamic_targets: Option<DynamicTargetPolicy>,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        Self::new_with_validated_adapters_and_policy(
            config,
            authority,
            validator,
            clock,
            adapters,
            None,
            None,
            false,
            BTreeMap::new(),
            dynamic_targets,
        )
    }

    /// Trusted-local recovery admission with identical pins, but no background
    /// receiver/patch recovery. The caller must not serve or start this handler.
    pub fn new_for_work_recovery(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Result<Self> {
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            Vec::new(),
            None,
            None,
            true,
        )
    }

    /// Finite trusted-local composition. Validate the entire set and its
    /// installed policy before recovery tasks or listeners can expose work.
    pub fn new_with_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
    ) -> Result<Self> {
        Self::new_with_adapters_inner(
            config, authority, validator, clock, adapters, None, None, false,
        )
    }

    /// Trusted startup composition. Providers exist before any recovery task can
    /// open a receiver; they never provision grants or reopen a second WAL.
    /// The composition owns these targets' surface pumps; no hidden adapter is started.
    #[cfg(feature = "native-engine")]
    pub fn new_with_entry_authorities(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        providers: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        Self::new_with_validated_adapters(
            config, authority, validator, clock, adapters, None, None, false, providers,
        )
    }

    /// Explicit finite browser composition, not activation/enrollment. The exact
    /// consumer's listener must not establish an independent epoch at install,
    /// before its selected origin can be authenticated. Its actual browser
    /// stream belongs to the explicit installed host attachment, not a hidden
    /// background socket pump. No target auto-starts.
    pub fn new_with_browser_work_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        binding: crate::browser_work::BrowserBinding,
    ) -> Result<Self> {
        if !binding.valid()
            || !config.targets.contains_key(&binding.browser_executor)
            || !adapters
                .iter()
                .any(|a| a.coglet == binding.browser_executor)
        {
            return Err("invalid_argument: exact browser consumer adapter required".into());
        }
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            adapters,
            Some(binding),
            None,
            false,
        )
    }

    /// Child-owned original speech composition. Reserves the exact origin BEFORE
    /// recovery can launch any listener. Uses the normal path/binding/UID/grant
    /// validation; unlike the test-only embedded constructor it skips no checks.
    /// Supplies no start, enrollment, private execution or disclosure authority.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_browser_original_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        binding: crate::browser_work::BrowserBinding,
        origin: String,
    ) -> Result<Self> {
        if !binding.valid()
            || origin == binding.browser_executor
            || !config.targets.contains_key(&origin)
            || !config.targets.contains_key(&binding.browser_executor)
            || !adapters.iter().any(|a| a.coglet == origin)
            || !adapters
                .iter()
                .any(|a| a.coglet == binding.browser_executor)
        {
            return Err("invalid_argument: exact original browser pair required".into());
        }
        Self::new_with_adapters_inner(
            config,
            authority,
            validator,
            clock,
            adapters,
            Some(binding),
            Some(origin),
            false,
        )
    }

    #[allow(clippy::too_many_arguments)] // one constructor validates normal and offline pins identically
    pub(super) fn new_with_adapters_inner(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
        browser_original_owner: Option<String>,
        offline_recovery: bool,
    ) -> Result<Self> {
        let adapters = validate_adapters(&config, adapters)?;
        Self::new_with_validated_adapters(
            config,
            authority,
            validator,
            clock,
            adapters,
            browser_clock_binding,
            browser_original_owner,
            offline_recovery,
            BTreeMap::new(),
        )
    }

    // In-process peer fixtures never bind adapter sockets. Keep their per-target
    // native grants without qualifying filesystem path/listener admission.
    #[cfg(all(
        any(test, feature = "integration-test-support"),
        unix,
        feature = "native-engine",
        feature = "browser-provider-native"
    ))]
    #[doc(hidden)]
    pub fn embedded_browser_peer_fixture(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: Vec<AdapterConfig>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
    ) -> Result<Self> {
        let mut bindings = BTreeMap::new();
        for a in adapters {
            let binding = crate::SurfaceBinding::from_config(
                &std::fs::read(&a.binding).map_err(|_| "fixture binding")?,
            )?;
            if !config.targets.contains_key(&a.coglet)
                || a.grants.as_ref().is_none_or(|g| g["coglet"] != a.coglet)
                || binding
                    != crate::SurfaceBinding::new(binding.surface().into(), vec![a.coglet.clone()])?
                || bindings.insert(a.coglet.clone(), (a, binding)).is_some()
            {
                return Err("invalid embedded fixture binding/grant".into());
            }
        }
        let handler = Self::new_with_validated_adapters(
            config,
            authority,
            validator,
            clock,
            bindings,
            browser_clock_binding,
            None,
            false,
            BTreeMap::new(),
        )?;
        // Reserve the fixture-owned adapters before signed install can launch a
        // socket pump. The embedded SurfaceSessions below are their sole owners.
        handler
            .inner
            .adapter_started
            .lock()
            .map_err(|_| "fixture lock")?
            .extend(
                handler
                    .inner
                    .adapters
                    .keys()
                    .filter(|target| {
                        // The selected installed browser path already suppresses its
                        // hidden pump and must still burn its real stream claim once.
                        handler
                            .inner
                            .browser_clock_binding
                            .as_ref()
                            .is_none_or(|binding| binding.browser_executor != **target)
                    })
                    .cloned(),
            );
        Ok(handler)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_with_validated_adapters(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: BTreeMap<String, (AdapterConfig, crate::SurfaceBinding)>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
        browser_original_owner: Option<String>,
        offline_recovery: bool,
        entry_authorities: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
    ) -> Result<Self> {
        Self::new_with_validated_adapters_and_policy(
            config,
            authority,
            validator,
            clock,
            adapters,
            browser_clock_binding,
            browser_original_owner,
            offline_recovery,
            entry_authorities,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_with_validated_adapters_and_policy(
        config: DeviceConfig,
        authority: Authority,
        validator: impl AsRef<Path>,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
        adapters: BTreeMap<String, (AdapterConfig, crate::SurfaceBinding)>,
        browser_clock_binding: Option<crate::browser_work::BrowserBinding>,
        browser_original_owner: Option<String>,
        offline_recovery: bool,
        entry_authorities: BTreeMap<String, Arc<dyn crate::RuntimeEntryAuthority>>,
        dynamic_targets_policy: Option<DynamicTargetPolicy>,
    ) -> Result<Self> {
        if let Some(policy) = &dynamic_targets_policy {
            policy.validate()?;
        }
        if entry_authorities
            .keys()
            .any(|id| !config.targets.contains_key(id))
            || (!cfg!(feature = "native-engine") && !entry_authorities.is_empty())
        {
            return Err("invalid installed entry authority selection".into());
        }
        if let Some(binding) = &browser_clock_binding
            && adapters
                .get(&binding.browser_executor)
                .is_none_or(|(_, b)| b.surface() != binding.browser_adapter)
        {
            return Err("permission_denied: browser adapter startup identity mismatch".into());
        }
        if config.hub == config.device {
            return Err("hub and device pins must differ".into());
        }
        if !config.catalog.is_array() || !config.grants.is_object() {
            return Err("catalog must be an array and grants an object".into());
        }
        for target in config.targets.values() {
            if target
                .gateway_origin
                .as_ref()
                .is_some_and(|origin| origin.contract_profile != target.contract_profile)
            {
                return Err("gateway origin target contract profile mismatch".into());
            }
            target.extension_catalog()?;
        }
        create_private_dir(&config.wal_root)?;
        create_private_dir(&config.quarantine)?;
        let store = AcceptedRefStore::new(authority.clone()).map_err(store_text)?;
        let patches =
            PatchStore::new(authority.clone()).map_err(manage_patch_receiver::store_text)?;
        let mut gates = BTreeMap::new();
        if let Some(profile) = &config.profile {
            profile.validate(&config.targets)?;
            for target in config.targets.keys() {
                gates.insert(target.clone(), OutputGate::new_closed());
            }
        }
        let daemon_instance = producer_ops::random_hex32()?;
        let receiver_drains = config
            .targets
            .keys()
            .map(|id| (id.clone(), Arc::new(tokio::sync::Mutex::new(()))))
            .collect();
        let patch_recovery = config
            .targets
            .keys()
            .map(|id| (id.clone(), Arc::new(tokio::sync::Notify::new())))
            .collect();
        let presence = crate::presence::PresenceTracker::new(
            format!("hub:{}", config.hub),
            config.targets.keys().cloned(),
        );
        let handler = Self {
            inner: Arc::new(Inner {
                transcript_export: Default::default(),
                offline_recovery,
                #[cfg(feature = "private-ownership-foundation")]
                private_fences: Mutex::new(private_transfer::new_fences(&config.targets)),
                #[cfg(feature = "private-ownership-foundation")]
                private_publications: Mutex::new(private_publication::new_registries(
                    &config.targets,
                )),
                #[cfg(feature = "private-ownership-foundation")]
                private_pending_reads: Mutex::new(BTreeMap::new()),
                #[cfg(feature = "private-ownership-foundation")]
                receiver_publication_authority: std::sync::OnceLock::new(),
                messages: std::sync::OnceLock::new(),
                config,
                adapters,
                receiver_drains: Mutex::new(receiver_drains),
                patch_recovery: Mutex::new(patch_recovery),
                dynamic_targets_policy,
                dynamic_targets: Mutex::new(BTreeMap::new()),
                authority,
                store,
                patches,
                validator: validator.as_ref().to_owned(),
                clock,
                services: Mutex::new(BTreeMap::new()),
                entry_authorities,
                #[cfg(feature = "native-engine")]
                databases: BTreeMap::new(),
                browser_clock_origins: Mutex::new(BTreeMap::new()),
                browser_clock_binding,
                browser_original_owner,
                adapter_started: Mutex::new(BTreeSet::new()),
                gates: Mutex::new(gates),
                daemon_instance,
                retained_here: Mutex::new(BTreeSet::new()),
                producer_started: AtomicBool::new(false),
                #[cfg(unix)]
                serving: Mutex::new(None),
                presence: Mutex::new(presence),
                #[cfg(feature = "native-engine")]
                trace_published: Mutex::new(BTreeMap::new()),
            }),
        };
        handler.load_persisted_dynamic_targets()?;
        // Must precede every recovery task and endpoint/guest admission. No old
        // queued transfer is executed using a new manage delegation.
        for target in handler.all_target_ids()? {
            handler
                .inner
                .store
                .require_settled(handler.inner.config.hub, &target)
                .map_err(|_| "unresolved or corrupt retired operation custody".to_owned())?;
        }
        // Validate local origin/schedule policy before recovery tasks can admit
        // work. A configured policy is not evidence of installed-target readiness.
        for target in handler.all_target_ids()? {
            handler.gateway_policy(&target)?;
        }
        // Nonmutating admission of EVERY original policy precedes any recovery
        // driver. A bad later target cannot leave an earlier target executing.
        if !handler.inner.adapters.is_empty() {
            for target in handler.inner.config.targets.keys() {
                let path = handler.wal(target);
                if path.try_exists().map_err(|e| e.to_string())? {
                    let store = DurableStore::open_pending(&path, false)?;
                    let state = store.state().ok_or("incomplete original WAL")?;
                    handler.verify_install_identity(target, &state["managed"]["identity"])?;
                }
            }
        }
        if !offline_recovery {
            handler.resume_manage_patches()?;
            handler.resume_receiver()?;
        }
        Ok(handler)
    }
}
