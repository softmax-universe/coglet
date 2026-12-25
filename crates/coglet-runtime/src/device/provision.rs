//! Router 2.3 `hub.provision` dynamic target admission and restart ceiling checks (ADR-0054).
use super::*;
use coglet_proto::authority::{DynamicProvisionInput, ProvisionStoreError};

/// Opt-in device-local policy bounding dynamically provisioned coglets.
/// Absent by default: `hub.provision` fails closed with `permission_denied`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicTargetPolicy {
    /// Maximum number of concurrently provisioned dynamic targets (1..=64).
    pub max_targets: usize,
    /// Minimum required generation on the connection-scoped `hub.provision` grant.
    pub provision_grant_generation: u64,
    /// Immutable contract profile assigned to dynamically provisioned targets.
    #[serde(default)]
    pub contract_profile: crate::ContractProfile,
    /// Exact hub methods permitted inside a spawned coglet's delegation/grants.
    pub allowed_methods: Vec<String>,
    /// Auto-admitted non-private operation grants (no approval proof required).
    #[serde(default)]
    pub allowed_operations: Vec<String>,
    /// Auto-admitted exclusive resource grants (no approval proof required).
    #[serde(default)]
    pub allowed_resources: Vec<String>,
    /// Optional 64-hex Ed25519 public key whose signed approval proof may admit
    /// requests outside the auto-admit lists (or when `require_approval` is true).
    #[serde(default)]
    pub approval_signer: Option<String>,
    /// Additional operations permitted ONLY with a valid `approval_signer` proof.
    #[serde(default)]
    pub approved_operations: Vec<String>,
    /// Additional resources permitted ONLY with a valid `approval_signer` proof.
    #[serde(default)]
    pub approved_resources: Vec<String>,
    /// If true, every dynamic spawn requires a valid `approval_signer` proof.
    #[serde(default)]
    pub require_approval: bool,
    /// Local manage path limits applied to dynamically provisioned targets.
    #[serde(default)]
    pub manage: ManageLimits,
    /// Optional native schedule template for dynamically provisioned targets.
    /// Each target receives a distinct deterministic `trace_id`.
    #[serde(default)]
    pub native_schedule: Option<Value>,
    #[serde(default)]
    pub trusted_extension_catalog: Option<TrustedExtensionCatalogPin>,
    #[serde(default)]
    pub trusted_extension_catalogs: Option<Vec<TrustedExtensionCatalogPin>>,
}

#[derive(Clone, Debug)]
pub(super) struct DynamicTargetEntry {
    pub pin: TargetPin,
    pub grants: Value,
    pub approved: bool,
    pub approval_signer: Option<String>,
    pub methods: Vec<String>,
}

fn check_unique_capabilities(list: &[String], max: usize, forbid_private: bool) -> Result<()> {
    if list.len() > max {
        return Err("dynamic target policy capability list exceeds bound".into());
    }
    let mut seen = BTreeSet::new();
    for item in list {
        validate("capability-name", &json!(item))?;
        if forbid_private && crate::catalog::private_kind(item) {
            return Err("private capability cannot be auto-admitted".into());
        }
        if !seen.insert(item.as_str()) {
            return Err("duplicate capability in dynamic target policy".into());
        }
    }
    Ok(())
}

fn check_ed25519_hex(hex_key: &str) -> Result<()> {
    if !coglet_proto::provision::valid_approval_signer(hex_key) {
        return Err("invalid approval_signer key".into());
    }
    Ok(())
}

impl DynamicTargetPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.max_targets == 0 || self.max_targets > 64 {
            return Err("dynamic_targets.max_targets must be 1..=64".into());
        }
        if self.provision_grant_generation == 0 {
            return Err("dynamic_targets.provision_grant_generation must be positive".into());
        }
        if self.allowed_methods.is_empty() || self.allowed_methods.len() > 17 {
            return Err("dynamic_targets.allowed_methods must contain 1..=17 methods".into());
        }
        let mut seen_methods = BTreeSet::new();
        for method in &self.allowed_methods {
            validate("hub-method", &json!(method))?;
            if coglet_proto::provision::forbidden_delegation_method(method) {
                return Err("forbidden method in dynamic_targets.allowed_methods".into());
            }
            if !seen_methods.insert(method.as_str()) {
                return Err("duplicate method in dynamic_targets.allowed_methods".into());
            }
        }
        check_unique_capabilities(&self.allowed_operations, 64, true)?;
        check_unique_capabilities(&self.allowed_resources, 32, false)?;
        check_unique_capabilities(&self.approved_operations, 64, false)?;
        check_unique_capabilities(&self.approved_resources, 32, false)?;
        if let Some(signer) = &self.approval_signer {
            check_ed25519_hex(signer)?;
        } else if self.require_approval
            || !self.approved_operations.is_empty()
            || !self.approved_resources.is_empty()
        {
            return Err(
                "approval_signer required when approval lists or require_approval set".into(),
            );
        }
        if self.trusted_extension_catalog.is_some() && self.trusted_extension_catalogs.is_some() {
            return Err("singular and plural catalogs are mutually exclusive".into());
        }
        let probe = self.synthesize_pin("coglet:probe", 1, 1);
        probe.extension_catalog()?;
        if let Some(schedule) = &probe.native_schedule {
            #[cfg(feature = "native-engine")]
            {
                let _: crate::NativeSchedule = serde_json::from_value(schedule.clone())
                    .map_err(|e| format!("invalid dynamic_targets native_schedule: {e}"))?;
            }
            #[cfg(not(feature = "native-engine"))]
            {
                let _ = schedule;
            }
        }
        Ok(())
    }

    pub(crate) fn synthesize_pin(
        &self,
        coglet: &str,
        grant_generation: u64,
        delegation_generation: u64,
    ) -> TargetPin {
        let native_schedule = self.native_schedule.as_ref().map(|template| {
            let mut value = template.clone();
            if let Some(map) = value.as_object_mut() {
                let trace_id =
                    digest(format!("dynamic-trace/{coglet}").as_bytes())[..32].to_owned();
                map.insert("trace_id".into(), json!(trace_id));
            }
            value
        });
        TargetPin {
            contract_profile: self.contract_profile,
            trusted_extension_catalog: self.trusted_extension_catalog.clone(),
            trusted_extension_catalogs: self.trusted_extension_catalogs.clone(),
            gateway_origin: None,
            manage: self.manage.clone(),
            grant_generation,
            delegation_generation,
            native_schedule,
            trace_archive: None,
        }
    }

    fn auto_admits(&self, operations: &[String], resources: &[String]) -> bool {
        !self.require_approval
            && operations.iter().all(|op| {
                !crate::catalog::private_kind(op) && self.allowed_operations.iter().any(|a| a == op)
            })
            && resources
                .iter()
                .all(|res| self.allowed_resources.iter().any(|a| a == res))
    }

    fn approved_ceiling_covers(&self, operations: &[String], resources: &[String]) -> bool {
        operations.iter().all(|op| {
            self.allowed_operations.iter().any(|a| a == op)
                || self.approved_operations.iter().any(|a| a == op)
        }) && resources.iter().all(|res| {
            self.allowed_resources.iter().any(|a| a == res)
                || self.approved_resources.iter().any(|a| a == res)
        })
    }
}

fn parse_capability_list(value: &Value, max: usize) -> Result<Vec<String>> {
    let items = value.as_array().ok_or("invalid_argument")?;
    if items.len() > max {
        return Err("invalid_argument".into());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let s = item.as_str().ok_or("invalid_argument")?;
        validate("capability-name", item).map_err(|_| "invalid_argument".to_owned())?;
        if !seen.insert(s) {
            return Err("invalid_argument".into());
        }
        out.push(s.to_owned());
    }
    Ok(out)
}

fn provision_store_text(error: ProvisionStoreError) -> String {
    match error {
        ProvisionStoreError::Conflict => "conflict",
        ProvisionStoreError::Authority(
            coglet_proto::authority::AuthorityError::PermissionDenied,
        ) => "permission_denied",
        ProvisionStoreError::Authority(
            coglet_proto::authority::AuthorityError::Unauthenticated,
        ) => "unauthenticated",
        ProvisionStoreError::Authority(
            coglet_proto::authority::AuthorityError::ResourceExhausted,
        ) => "resource_exhausted",
        ProvisionStoreError::Authority(
            coglet_proto::authority::AuthorityError::InvalidArgument,
        ) => "invalid_argument",
        ProvisionStoreError::Authority(coglet_proto::authority::AuthorityError::Storage) => {
            "unavailable"
        }
    }
    .into()
}

impl DeviceHandler {
    pub(super) fn register_dynamic_target_live(
        &self,
        coglet: &str,
        entry: DynamicTargetEntry,
        spawn_recovery: bool,
    ) -> Result<()> {
        self.inner
            .dynamic_targets
            .lock()
            .map_err(|_| "unavailable")?
            .insert(coglet.to_owned(), entry);
        self.inner
            .receiver_drains
            .lock()
            .map_err(|_| "unavailable")?
            .entry(coglet.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())));
        let notify = {
            let mut map = self
                .inner
                .patch_recovery
                .lock()
                .map_err(|_| "unavailable")?;
            let is_new = !map.contains_key(coglet);
            let notify = map
                .entry(coglet.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
                .clone();
            is_new.then_some(notify)
        };
        if self.inner.config.profile.is_some() {
            self.inner
                .gates
                .lock()
                .map_err(|_| "unavailable")?
                .entry(coglet.to_owned())
                .or_insert_with(OutputGate::new_closed);
        }
        #[cfg(feature = "private-ownership-foundation")]
        {
            self.inner
                .private_fences
                .lock()
                .map_err(|_| "unavailable")?
                .entry(coglet.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::RwLock::new(())));
            self.inner
                .private_publications
                .lock()
                .map_err(|_| "unavailable")?
                .entry(coglet.to_owned())
                .or_insert_with(private_publication::new_registry);
        }
        if let Ok(mut presence) = self.inner.presence.lock() {
            presence.register_hosted(coglet.to_owned());
        }
        if spawn_recovery
            && !self.inner.offline_recovery
            && let Some(notify) = notify
            && tokio::runtime::Handle::try_current().is_ok()
        {
            self.spawn_patch_recovery_task(coglet.to_owned(), notify)?;
        }
        Ok(())
    }

    pub(super) fn load_persisted_dynamic_targets(&self) -> Result<()> {
        let records = self
            .inner
            .authority
            .load_dynamic_targets(self.inner.config.hub)
            .map_err(|_| "unavailable".to_owned())?;
        for record in records {
            if self.inner.config.targets.contains_key(&record.target) {
                return Err("persisted dynamic target collides with static target".into());
            }
            let grant_generation = record.pin_json["grant_generation"]
                .as_u64()
                .ok_or("corrupt persisted dynamic target")?;
            let delegation_generation = record.pin_json["delegation_generation"]
                .as_u64()
                .ok_or("corrupt persisted dynamic target")?;
            let approved = record.pin_json["approved"].as_bool().unwrap_or(false);
            let approval_signer = record.pin_json["approval_signer"]
                .as_str()
                .map(str::to_owned);
            let methods: Vec<String> = record.pin_json["methods"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let persisted_profile: crate::ContractProfile =
                serde_json::from_value(record.pin_json["contract_profile"].clone())
                    .unwrap_or_default();
            let pin = if let Some(policy) = &self.inner.dynamic_targets_policy {
                let mut pin =
                    policy.synthesize_pin(&record.target, grant_generation, delegation_generation);
                // Keep the original persisted contract_profile on the entry so
                // check_dynamic_target_policy detects profile drift on restart.
                pin.contract_profile = persisted_profile;
                pin
            } else {
                // Keep target visible so restart recovery can durably fault any
                // previously running WAL rather than silently ignoring it.
                TargetPin {
                    contract_profile: persisted_profile,
                    trusted_extension_catalog: None,
                    trusted_extension_catalogs: None,
                    gateway_origin: None,
                    manage: ManageLimits::default(),
                    grant_generation,
                    delegation_generation,
                    native_schedule: None,
                    trace_archive: None,
                }
            };
            self.register_dynamic_target_live(
                &record.target,
                DynamicTargetEntry {
                    pin,
                    grants: record.grants_json,
                    approved,
                    approval_signer,
                    methods,
                },
                false,
            )?;
        }
        Ok(())
    }

    /// Re-verify a dynamic target against the CURRENT local `dynamic_targets`
    /// policy ceiling (used both during restart recovery AND on every live
    /// lifecycle/manage/patch/action admission). Tightening, rotating
    /// `approval_signer`, or removing `dynamic_targets` refuses admission and
    /// prevents bypassed restarts.
    pub(super) fn check_dynamic_target_policy(&self, coglet: &str) -> Result<()> {
        let (entry, count) = {
            let map = self
                .inner
                .dynamic_targets
                .lock()
                .map_err(|_| "unavailable")?;
            (map.get(coglet).cloned(), map.len())
        };
        let Some(entry) = entry else {
            return Ok(());
        };
        let policy = self
            .inner
            .dynamic_targets_policy
            .as_ref()
            .ok_or("permission_denied")?;
        if count > policy.max_targets
            || entry.pin.contract_profile != policy.contract_profile
            || entry.methods.is_empty()
            || entry
                .methods
                .iter()
                .any(|m| !policy.allowed_methods.iter().any(|allowed| allowed == m))
        {
            return Err("permission_denied".into());
        }
        let operations = parse_capability_list(&entry.grants["operations"], 64)
            .map_err(|_| "permission_denied")?;
        let resources = parse_capability_list(&entry.grants["resources"], 32)
            .map_err(|_| "permission_denied")?;
        if policy.auto_admits(&operations, &resources) {
            return Ok(());
        }
        if entry.approved
            && policy.approval_signer.is_some()
            && policy.approval_signer == entry.approval_signer
            && policy.approved_ceiling_covers(&operations, &resources)
        {
            return Ok(());
        }
        Err("permission_denied".into())
    }

    pub(super) fn is_dynamic_target(&self, coglet: &str) -> bool {
        self.inner
            .dynamic_targets
            .lock()
            .is_ok_and(|map| map.contains_key(coglet))
    }

    pub(super) async fn provision(
        &self,
        context: RequestContext,
        request: Value,
        coglet: String,
    ) -> Result<Value> {
        let Some(policy) = self.inner.dynamic_targets_policy.clone() else {
            return Err("permission_denied".into());
        };
        if self.inner.config.targets.contains_key(&coglet) {
            return Err("conflict".into());
        }
        let params = &request["params"];
        let grant_generation = params["grant_generation"]
            .as_u64()
            .filter(|g| *g > 0)
            .ok_or("invalid_argument")?;
        let delegation = params["delegation"].clone();
        let delegation_generation = delegation["statement"]["generation"]
            .as_u64()
            .filter(|g| *g > 0)
            .ok_or("invalid_argument")?;
        let operations = parse_capability_list(&params["operations"], 64)?;
        let resources = parse_capability_list(&params["resources"], 32)?;
        let now = (self.inner.clock)();
        let methods = coglet_proto::signing::delegation_methods(
            &delegation,
            coglet.strip_prefix("coglet:").ok_or("invalid_argument")?,
            now,
        )
        .map_err(|_| "invalid_argument".to_owned())?;
        let mut seen_methods = BTreeSet::new();
        if methods.is_empty()
            || methods.iter().any(|m| {
                coglet_proto::provision::forbidden_delegation_method(m)
                    || !policy.allowed_methods.iter().any(|allowed| allowed == m)
                    || !seen_methods.insert(m.as_str())
            })
        {
            return Err("permission_denied".into());
        }
        let (approved, approval_signer, approval_expires) =
            if policy.auto_admits(&operations, &resources) {
                (false, None, None)
            } else {
                if !policy.approved_ceiling_covers(&operations, &resources) {
                    return Err("permission_denied".into());
                }
                let signer = policy
                    .approval_signer
                    .as_deref()
                    .ok_or("permission_denied")?;
                let approval = params.get("approval").ok_or("permission_denied")?;
                // Check cryptographic binding here; enforce `now < approval_expires`
                // atomically inside `provision_dynamic_target` on fresh admission so
                // authorized idempotent retries still return their committed receipt.
                let exp = coglet_proto::provision::verify_approval_binding(
                    approval,
                    signer,
                    &self.inner.config.hub.to_string(),
                    &self.inner.config.device.to_string(),
                    &coglet,
                    grant_generation,
                    delegation_generation,
                    &operations,
                    &resources,
                    None,
                )
                .map_err(|_| "permission_denied".to_owned())?;
                (true, Some(signer.to_owned()), Some(exp))
            };

        let pin = policy.synthesize_pin(&coglet, grant_generation, delegation_generation);
        let grants = json!({
            "coglet": coglet,
            "operations": operations,
            "resources": resources,
        });
        let pin_json = json!({
            "contract_profile": policy.contract_profile,
            "grant_generation": grant_generation,
            "delegation_generation": delegation_generation,
            "approved": approved,
            "approval_signer": approval_signer,
            "methods": methods,
        });
        let intent = self.operation_intent(&request)?;
        let operation_id = request["correlation_id"]
            .as_str()
            .ok_or("invalid_argument")?
            .to_owned();
        let scope = Self::scope(&request);
        let handler = self.clone();
        let target_clone = coglet.clone();
        let grants_clone = grants.clone();
        let methods_clone = methods.clone();
        let entry = DynamicTargetEntry {
            pin,
            grants,
            approved,
            approval_signer,
            methods,
        };
        // Commit durable authority state AND activate the live target inside
        // the same cancellation-independent blocking task so dropping the
        // request waiter can never leave durable state without live activation.
        tokio::task::spawn_blocking(move || -> Result<Value> {
            if tokio::time::Instant::now() >= context.deadline {
                return Err("unavailable".into());
            }
            let receipt = handler
                .inner
                .authority
                .provision_dynamic_target(
                    DynamicProvisionInput {
                        hub: handler.inner.config.hub,
                        device: handler.inner.config.device,
                        target: &target_clone,
                        scope: &scope,
                        provision_grant_generation: policy.provision_grant_generation,
                        max_targets: policy.max_targets,
                        operation_id: &operation_id,
                        intent: &intent,
                        delegation: &delegation,
                        admitted_methods: &methods_clone,
                        grant_generation,
                        approval_expires,
                        pin_json: &pin_json,
                        grants_json: &grants_clone,
                    },
                    handler.clock_fn(),
                )
                .map_err(provision_store_text)?;
            validate("hub-mutation-receipt", &receipt)?;
            handler.register_dynamic_target_live(&target_clone, entry, true)?;
            Ok(receipt)
        })
        .await
        .map_err(|_| "unavailable".to_owned())?
    }
}
