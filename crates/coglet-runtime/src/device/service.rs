//! Shared service custody and configured target admission.
use super::*;

impl DeviceHandler {
    pub(super) fn bind_installed_entry(
        &self,
        coglet: &str,
        service: &mut RuntimeService,
    ) -> Result<()> {
        service.transcript_export = self.inner.transcript_export.clone();
        if let Some(messages) = self.inner.messages.get() {
            // A target without grants of its own holds none for messages.
            let grants = self.effective_grants(coglet).unwrap_or_default();
            messages.bind(service, &grants)?;
        }
        if let Some(provider) = self.inner.entry_authorities.get(coglet) {
            #[cfg(feature = "native-engine")]
            service.bind_entry_authority(provider.clone())?;
            #[cfg(not(feature = "native-engine"))]
            {
                let _ = (provider, service);
                return Err("native entry unavailable".into());
            }
        }
        Ok(())
    }
    pub(super) fn effective_grants(&self, target: &str) -> Result<Value> {
        if let Some((adapter, _)) = self.inner.adapters.get(target)
            && let Some(grants) = &adapter.grants
        {
            if grants["coglet"] != target {
                return Err("permission_denied".into());
            }
            return Ok(grants.clone());
        }
        let dynamic = self
            .inner
            .dynamic_targets
            .lock()
            .map_err(|_| "unavailable")?;
        if let Some(entry) = dynamic.get(target) {
            if entry.grants["coglet"] != target {
                return Err("permission_denied".into());
            }
            return Ok(entry.grants.clone());
        }
        drop(dynamic);
        let grants = &self.inner.config.grants;
        if grants["coglet"] != target {
            return Err("permission_denied".into());
        }
        Ok(grants.clone())
    }

    pub(super) fn all_target_ids(&self) -> Result<Vec<String>> {
        let mut ids: Vec<String> = self.inner.config.targets.keys().cloned().collect();
        let dynamic = self
            .inner
            .dynamic_targets
            .lock()
            .map_err(|_| "unavailable")?;
        ids.extend(dynamic.keys().cloned());
        Ok(ids)
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn private_fence(&self, target: &str) -> Option<Arc<tokio::sync::RwLock<()>>> {
        self.inner.private_fences.lock().ok()?.get(target).cloned()
    }

    #[cfg(feature = "private-ownership-foundation")]
    pub(super) fn private_registry(
        &self,
        target: &str,
    ) -> Option<Arc<private_publication::Registry>> {
        self.inner
            .private_publications
            .lock()
            .ok()?
            .get(target)
            .cloned()
    }

    pub(super) fn receiver_drain(&self, coglet: &str) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.inner.receiver_drains.lock().ok()?.get(coglet).cloned()
    }

    pub(super) fn patch_notify(&self, coglet: &str) -> Option<Arc<tokio::sync::Notify>> {
        self.inner.patch_recovery.lock().ok()?.get(coglet).cloned()
    }

    pub(super) fn output_gate(&self, coglet: &str) -> Option<Arc<OutputGate>> {
        self.inner.gates.lock().ok()?.get(coglet).cloned()
    }

    pub fn config(&self) -> &DeviceConfig {
        &self.inner.config
    }
    /// Installed coordinator, if this process already opened it. Tests may share
    /// this `Arc` with an adapter listener; it is not a security bypass.
    pub fn share_service(&self, coglet: &str) -> Option<Arc<Mutex<RuntimeService>>> {
        self.inner.services.lock().ok()?.get(coglet).cloned()
    }

    pub(super) fn pin(&self, coglet: &str) -> std::result::Result<TargetPin, &'static str> {
        if let Some(pin) = self.inner.config.targets.get(coglet) {
            return Ok(pin.clone());
        }
        self.inner
            .dynamic_targets
            .lock()
            .map_err(|_| "unavailable")?
            .get(coglet)
            .map(|entry| entry.pin.clone())
            .ok_or("permission_denied")
    }

    pub(super) fn pinned_peer(
        &self,
        context: &RequestContext,
    ) -> std::result::Result<(), &'static str> {
        if context.peer != self.inner.config.hub || context.local != self.inner.config.device {
            Err("permission_denied")
        } else {
            Ok(())
        }
    }

    pub(super) fn scope(request: &Value) -> Scope {
        Scope {
            actor: request["context"]["actor"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            ticket: request["context"]["ticket"].as_str().map(str::to_owned),
        }
    }

    pub(super) fn grant(method: &str, coglet: &str, generation: u64) -> Grant {
        Grant {
            method: method.into(),
            target: Some(coglet.into()),
            expires: 0,
            generation,
        }
    }

    pub(super) fn clock_fn(&self) -> impl Fn() -> Option<u64> + Send + 'static + use<> {
        let clock = self.inner.clock.clone();
        move || clock()
    }

    pub(super) fn wal(&self, coglet: &str) -> PathBuf {
        self.inner
            .config
            .wal_root
            .join(digest(coglet.as_bytes()))
            .join("state.wal")
    }
    pub(super) fn check_setup_profile(&self, coglet: &str, setup: &Value) -> Result<()> {
        if ContractProfile::from_setup(setup)? != self.pin(coglet)?.contract_profile {
            return Err("installed target contract profile mismatch".into());
        }
        Ok(())
    }

    pub(super) fn admit_target_manifest(&self, coglet: &str, setup: &Value) -> Result<()> {
        self.check_setup_profile(coglet, setup)?;
        self.admit_configured_manifest(coglet, &setup["manifest"])
            .map_err(|error| match error {
                crate::admission::ManifestAdmissionError::PermissionDenied(_) => {
                    "permission_denied".into()
                }
                crate::admission::ManifestAdmissionError::Invalid(reason) => reason,
            })
    }

    pub(super) fn admit_configured_manifest(
        &self,
        coglet: &str,
        manifest: &Value,
    ) -> std::result::Result<(), crate::admission::ManifestAdmissionError> {
        let grants = self.effective_grants(coglet)?;
        let profile = self.pin(coglet)?.contract_profile;
        let mut catalog = self.inner.config.catalog.clone();
        if let Some(messages) = self.inner.messages.get() {
            catalog
                .as_array_mut()
                .ok_or_else(|| "invalid catalog".to_owned())?
                .push(messages.catalog_entry());
        }
        #[cfg(feature = "native-engine")]
        if let Some(database) = self.inner.databases.get(coglet) {
            database.validate(manifest, &grants, profile)?;
            return crate::admission::admit_manifest_permissions(
                manifest,
                &catalog,
                &grants,
                profile,
            );
        }
        crate::admission::admit_manifest_typed(
            manifest,
            &catalog,
            &grants,
            profile,
        )
    }

    /// Before recovery, so that it admits and binds with the listed names.
    pub(crate) fn bind_messages(&self, messages: Arc<crate::CogentMessages>) -> Result<()> {
        self.inner
            .messages
            .set(messages)
            .map_err(|_| "message router already bound".into())
    }

    /// One router pass over the opened coglets.
    pub(crate) fn deliver_messages(&self) {
        let Some(messages) = self.inner.messages.get() else {
            return;
        };
        if self.require_kill_clear().err().as_deref() == Some("permission_denied") {
            return;
        }
        let Ok(services) = self.inner.services.lock().map(|s| s.clone()) else {
            return;
        };
        messages.deliver(&services, &|service| service.supervised_now());
    }

    pub(super) fn open_service(
        &self,
        coglet: &str,
        setup: &Value,
    ) -> Result<Arc<Mutex<RuntimeService>>> {
        self.check_setup_profile(coglet, setup)?;
        let catalog = self.pin(coglet)?.extension_catalog()?;
        let path = self.wal(coglet);
        if let Some(parent) = path.parent() {
            create_private_dir(parent)?;
        }
        let mut services = self
            .inner
            .services
            .lock()
            .map_err(|_| "unavailable".to_owned())?;
        if let Some(existing) = services.get(coglet) {
            let locked = existing.lock().map_err(|_| "unavailable")?;
            self.check_gateway_policy(coglet, &locked)?;
            return Ok(existing.clone());
        }
        let mut opened = RuntimeService::open_with_catalog_and_gateway_origin(
            &path,
            setup,
            QUEUE,
            catalog,
            self.gateway_policy(coglet)?,
        )?;
        self.bind_installed_entry(coglet, &mut opened)?;
        let shared = Arc::new(Mutex::new(opened));
        services.insert(coglet.to_owned(), shared.clone());
        Ok(shared)
    }

    pub(super) fn gateway_policy(&self, coglet: &str) -> Result<Option<crate::GatewayOriginPin>> {
        let target = self.pin(coglet)?;
        if let Some(pin) = &target.gateway_origin {
            if pin.contract_profile != target.contract_profile {
                return Err("gateway origin target contract profile mismatch".into());
            }
            if !cfg!(feature = "native-engine") {
                return Err("gateway origin requires native-engine support".into());
            }
            let schedule = target
                .native_schedule
                .as_ref()
                .ok_or("gateway origin requires native schedule")?;
            #[cfg(feature = "native-engine")]
            let _: crate::NativeSchedule = serde_json::from_value(schedule.clone())
                .map_err(|e| format!("gateway origin invalid native schedule: {e}"))?;
            if pin.coglet != coglet || schedule["trace_id"] != pin.trace_id {
                return Err("gateway origin configured target/schedule mismatch".into());
            }
        }
        Ok(target.gateway_origin.clone())
    }

    pub(super) fn check_gateway_policy(
        &self,
        coglet: &str,
        service: &RuntimeService,
    ) -> Result<()> {
        if service.contract_profile() != self.pin(coglet)?.contract_profile {
            return Err("cached target contract profile mismatch".into());
        }
        if self.gateway_policy(coglet)?.as_ref() != service.gateway_origin() {
            return Err("gateway origin cached policy mismatch".into());
        }
        Ok(())
    }

    pub(super) fn operation_intent(&self, request: &Value) -> Result<String> {
        Ok(digest(&crate::cbor(&json!({
            "peer":self.inner.config.hub.to_string(),
            "method":request["method"], "target":request["target"],
            "params":request["params"], "context":request["context"]
        }))?))
    }

    pub(super) fn enable_native(&self, coglet: &str, service: &mut RuntimeService) -> Result<()> {
        #[cfg(feature = "native-engine")]
        if self.inner.databases.contains_key(coglet) {
            return Err("database targets require DatabaseStep execution".into());
        }
        let schedule = self
            .pin(coglet)?
            .native_schedule
            .clone()
            .ok_or("native schedule required; no mock fallback")?;
        #[cfg(feature = "native-engine")]
        {
            service.enable_native(serde_json::from_value(schedule).map_err(|e| e.to_string())?)
        }
        #[cfg(not(feature = "native-engine"))]
        {
            let _ = (schedule, service);
            Err("native-engine feature unavailable; no mock fallback".into())
        }
    }

    pub(crate) fn require_kill_clear(&self) -> Result<()> {
        let Some(path) = &self.inner.config.kill_switch else {
            return Err("unavailable".into());
        };
        let raw = std::fs::read(path).map_err(|_| "unavailable".to_owned())?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| "unavailable".to_owned())?;
        match value {
            Value::Object(map)
                if map.len() == 1 && map.get("latched") == Some(&Value::Bool(false)) =>
            {
                Ok(())
            }
            Value::Object(map)
                if map.len() == 1 && map.get("latched") == Some(&Value::Bool(true)) =>
            {
                Err("permission_denied".into())
            }
            _ => Err("unavailable".into()),
        }
    }
}
