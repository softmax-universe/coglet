//! Authority established only by authenticated, negotiated surface messages.
use crate::ContractProfileExt;
use super::*;

// This admission path exists only in native-engine builds. Keep its proof
// under the same feature gate so the default portable runtime still tests.
#[cfg(all(test, feature = "native-engine"))]
mod execution_subscription_tests {
    use super::*;

    #[test]
    fn local_face_manifest_is_admitted_without_cloud_work_authority() {
        let manifest: Value =
            serde_json::from_str(include_str!("../../../coglets/face/manifest.json")).unwrap();
        let coglet = manifest["id"].as_str().unwrap().to_owned();
        let mut session = SurfaceSession::new(
            SurfaceBinding::new(format!("surface:{}", "b".repeat(64)), vec![coglet.clone()])
                .unwrap(),
        );
        session.negotiated = true;
        session.stopped = false;
        session.mapping = Some((0, 0));
        // Local Face host: speech.control + expression.control, not cloud
        // speech.session/work. Keep admission strict for unadvertised events.
        let operations = [
            "speech.start",
            "speech.partial",
            "speech.end",
            "speech.position",
            "speech.barge_in",
            "speech.speak_chunk",
            "speech.stop",
            "speech.backchannel",
            "expression.set_expression",
        ];
        for operation in operations {
            session.operations.insert(
                operation.into(),
                BTreeSet::from(["event".into(), "action".into()]),
            );
        }
        session.grants.insert(coglet.clone(), json!({"coglet":coglet,
            "operations":operations,"resources":["audio.mic","audio.speaker","display.face"],"expires":1000}));
        assert!(
            session.execution_grants(&manifest, 1).unwrap().is_some(),
            "baseline Face must execute on the local adapter without cloud work grants"
        );
        for unsupported in ["speech.tool_call", "speech.work_intent", "speech.work_done"] {
            let mut cloud = manifest.clone();
            cloud["subscriptions"]
                .as_array_mut()
                .unwrap()
                .push(json!(unsupported));
            assert!(session.execution_grants(&cloud, 1).unwrap().is_none());
        }
    }

    #[test]
    fn execution_source_never_borrows_another_sources_resource_half_grant() {
        let coglet = format!("coglet:{}", "a".repeat(64));
        let mut session = SurfaceSession::new(
            SurfaceBinding::new(format!("surface:{}", "b".repeat(64)), vec![coglet.clone()])
                .unwrap(),
        );
        session.negotiated = true;
        session.stopped = false;
        session.mapping = Some((0, 0));
        session.operations.insert(
            "speech.work_result".into(),
            BTreeSet::from(["action".into()]),
        );
        session.grants.insert(
            coglet.clone(),
            json!({"coglet":coglet,
            "operations":["speech.work_result"],"resources":["audio.mic"],"expires":10_000_000}),
        );
        let half = session.execution_source(&coglet, 1).unwrap().unwrap();
        assert!(half.pin.operations.is_empty());
        assert_eq!(
            half.until, 3_000_000,
            "sampling does not renew original inactivity"
        );
        session.grants.get_mut(&coglet).unwrap()["resources"] =
            json!(["audio.mic", "audio.speaker"]);
        let full = session.execution_source(&coglet, 2).unwrap().unwrap();
        assert!(full.pin.operations.contains("speech.work_result"));
        assert!(
            session
                .execution_source(&coglet, 3_000_000)
                .unwrap()
                .is_none()
        );
        session.killed = true;
        assert!(session.execution_source(&coglet, 2).unwrap().is_none());
        assert!(full.live.load(std::sync::atomic::Ordering::SeqCst));
        drop(session);
        assert!(
            !full.live.load(std::sync::atomic::Ordering::SeqCst),
            "dropping a session revokes cached authority without waiting for a pump"
        );
    }

    #[test]
    fn action_outcome_subscription_is_not_a_capability_grant() {
        let coglet = format!("coglet:{}", "a".repeat(64));
        let mut session = SurfaceSession::new(
            SurfaceBinding::new(format!("surface:{}", "b".repeat(64)), vec![coglet.clone()])
                .unwrap(),
        );
        session.negotiated = true;
        session.stopped = false;
        session.mapping = Some((0, 0));
        session.operations.insert(
            "speech.speak_chunk".into(),
            BTreeSet::from(["action".into()]),
        );
        session.grants.insert(
            coglet.clone(),
            json!({
                "coglet":coglet,"operations":["speech.speak_chunk"],
                "resources":["audio.speaker"],"expires":1000
            }),
        );
        let mut manifest = json!({"id":coglet,"exclusive_outputs":["audio.speaker"],
            "required_capabilities":["speech.speak_chunk"],"subscriptions":["action.outcome"]});
        assert!(session.execution_grants(&manifest, 1).unwrap().is_some());
        // The receipt is not authority for any adapter operation, nor may a
        // manifest request it as an executable capability.
        assert!(
            session
                .authorize(&coglet, "action.outcome", "event", 1)
                .is_err()
        );
        manifest["subscriptions"] = json!(["speech.start"]);
        assert!(session.execution_grants(&manifest, 1).unwrap().is_none());
        manifest["subscriptions"] = json!([]);
        manifest["required_capabilities"] = json!(["action.outcome"]);
        assert!(session.execution_grants(&manifest, 1).unwrap().is_none());
    }
}

impl SurfaceSession {
    /// ADR-0014 trusted in-process constructor, never transport negotiation.
    pub fn with_echo_fixture(
        binding: SurfaceBinding,
        service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> Result<Self> {
        if !service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .catalog
            .is_echo_fixture()
        {
            return Err("echo fixture requires an explicitly trusted fixture service".into());
        }
        let mut session = Self::with_service(binding, service)?;
        std::sync::Arc::make_mut(&mut session.catalog).set_echo_fixture(true);
        Ok(session)
    }
    /// A live endpoint's epoch high-water mark belongs to the durable runtime,
    /// not a transport connection. Probe-only new() sessions have no persistence.
    pub fn with_service(
        binding: SurfaceBinding,
        service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> Result<Self> {
        Self::attach_service(
            binding,
            service,
            #[cfg(unix)]
            None,
        )
    }

    #[cfg(unix)]
    pub(crate) fn with_native_mcp_service(
        binding: SurfaceBinding,
        service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
        authority: std::sync::Arc<crate::native_mcp::NativeMcpAuthority>,
    ) -> Result<Self> {
        Self::attach_service(binding, service, Some(authority))
    }

    fn attach_service(
        binding: SurfaceBinding,
        service: std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
        #[cfg(unix)] native_mcp: Option<std::sync::Arc<crate::native_mcp::NativeMcpAuthority>>,
    ) -> Result<Self> {
        let mut session = Self::new(binding);
        {
            #[allow(unused_mut)]
            let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
            #[cfg(unix)]
            {
                if let Some(authority) = &native_mcp {
                    authority.check_live()?;
                    guard.check_native_mcp_service(&session.binding, authority)?;
                    guard.supervised_now()?;
                    authority.check_live()?;
                    guard.enable_phase_sink();
                }
                // Ordinary sessions may share a surface. A native attachment
                // reserves it exclusively, including before hello or grants.
                guard
                    .surface_attachments
                    .retain(|_, (owner, _)| owner.strong_count() != 0);
                let native = native_mcp.is_some();
                let attachment =
                    match guard.surface_attachments.get(session.surface()).and_then(
                        |(owner, exclusive)| owner.upgrade().map(|owner| (owner, *exclusive)),
                    ) {
                        Some((_, exclusive)) if native || exclusive => {
                            return Err(
                                "surface already has an exclusive attachment or active peer".into(),
                            );
                        }
                        Some((owner, _)) => owner,
                        None => {
                            let owner = std::sync::Arc::new(());
                            guard.surface_attachments.insert(
                                session.surface().to_owned(),
                                (std::sync::Arc::downgrade(&owner), native),
                            );
                            owner
                        }
                    };
                session.attachment = Some(attachment);
                session.native_mcp = native_mcp;
            }
            session.phase = guard.phase_sink();
            session.ceiling = guard.contract_profile();
            session.catalog = guard.catalog.clone();
            session.epoch = guard.surface_epoch(session.surface());
        }
        // A normal adapter constructor must not inherit fixture admission.
        std::sync::Arc::make_mut(&mut session.catalog).set_echo_fixture(false);
        session.service = Some(service);
        Ok(session)
    }

    /// Readiness requires an installed, live grant for the exact reviewed set.
    #[cfg(unix)]
    pub(crate) fn native_mcp_ready(&self, now: u64) -> bool {
        let Some(authority) = &self.native_mcp else {
            return false;
        };
        if self.stopped || self.closed || authority.check_live().is_err() {
            return false;
        }
        let Some(grant) = self
            .binding
            .native_mcp_owner()
            .ok()
            .and_then(|owner| self.grants.get(owner))
        else {
            return false;
        };
        self.surface_now(now).is_ok_and(|clock| {
            grant["expires"]
                .as_u64()
                .is_some_and(|expiry| expiry > clock)
        }) && grant["operations"]
            .as_array()
            .is_some_and(|ops| authority.has_operations(ops))
    }

    #[cfg(unix)]
    pub(super) fn native_frame_grant(&self, coglet: &str, now: u64) -> Result<NativeFrameGrant> {
        let clock = self.surface_now(now)?;
        let remaining = self
            .grants
            .get(coglet)
            .and_then(|grant| grant["expires"].as_u64())
            .and_then(|expiry| expiry.checked_sub(clock))
            .filter(|remaining| *remaining > 0)
            .ok_or("expired native peer grant")?;
        let until = now
            .checked_add(remaining)
            .ok_or("grant expiry overflow")?
            .min(
                self.last_received
                    .checked_add(3_000_000)
                    .ok_or("inactivity overflow")?,
            );
        Ok(NativeFrameGrant {
            epoch: self.epoch,
            until,
        })
    }

    pub(crate) fn check_reconciliation_binding(&self, coglet: &str, now: u64) -> Result<()> {
        if self.closed
            || self.input_pending
            || !self.negotiated
            || now < self.runtime_clock
            || now.saturating_sub(self.last_received) >= 3_000_000
            || !self.binding.permitted_coglets.iter().any(|c| c == coglet)
        {
            return Err("inactive or unbound reconciliation link".into());
        }
        Ok(())
    }
    pub(crate) fn check_single_owner(&self, coglet: &str) -> Result<()> {
        if self.binding.permitted_coglets.len() != 1 || self.binding.permitted_coglets[0] != coglet
        {
            return Err("extension requires its single supervisor-bound owner".into());
        }
        Ok(())
    }
    pub fn surface(&self) -> &str {
        self.binding.surface()
    }
    /// Actual local receiver association, not a principal/epoch comparison or
    /// an execution grant. Unattached fixture sessions never match a service.
    pub fn belongs_to_service(
        &self,
        service: &std::sync::Arc<std::sync::Mutex<crate::RuntimeService>>,
    ) -> bool {
        self.service
            .as_ref()
            .is_some_and(|actual| std::sync::Arc::ptr_eq(actual, service))
    }

    pub fn grant_epoch(&self) -> u64 {
        self.epoch
    }
    pub(crate) fn event_lease(&self, coglet: &str, operation: &str, now: u64) -> Result<u64> {
        self.authorize(coglet, operation, "event", now)?;
        now.checked_add(
            self.grants[coglet]["expires"]
                .as_u64()
                .unwrap()
                .checked_sub(self.surface_now(now)?)
                .ok_or("expired grant")?,
        )
        .ok_or("grant expiry overflow".into())
    }
    pub(super) fn surface_now(&self, now: u64) -> Result<u64> {
        if self.closed
            || self.input_pending
            || !self.negotiated
            || now < self.runtime_clock
            || now.saturating_sub(self.last_received) >= 3_000_000
        {
            return Err("inactive surface link".into());
        }
        let (runtime, surface) = self.mapping.ok_or("missing surface clock mapping")?;
        surface
            .checked_add(now.checked_sub(runtime).ok_or("runtime clock rollback")?)
            .ok_or("surface clock overflow".into())
    }
    /// Trusted in-process hosts only: keep this session's grant for `coglet`,
    /// so queued private events survive disconnect and restart until it
    /// expires or the source gets a newer epoch.
    #[cfg(feature = "private-ownership-foundation")]
    pub fn retain_grant(&self, coglet: &str, holder: &str, now: u64) -> Result<()> {
        let grant = self.grants.get(coglet).ok_or("permission_denied")?;
        let remaining = grant["expires"]
            .as_u64()
            .ok_or("grant expiry")?
            .checked_sub(self.surface_now(now)?)
            .ok_or("expired grant")?;
        let expires = now.checked_add(remaining).ok_or("grant expiry overflow")?;
        self.service
            .as_ref()
            .ok_or("permission_denied")?
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .retain_surface_grant(self.surface(), self.epoch, expires, grant.clone(), holder)
    }
    /// Reinstall the retained grant at its original epoch and expiry, after
    /// hello and capabilities. `false`: there is none still current, so the
    /// caller sends a new grant epoch, which discards what was queued.
    #[cfg(feature = "private-ownership-foundation")]
    pub fn resume_retained_grant(&mut self, now: u64) -> Result<bool> {
        let clock = self.surface_now(now)?;
        let Some(service) = &self.service else {
            return Ok(false);
        };
        let retained = service
            .lock()
            .map_err(|_| "runtime service poisoned")?
            .retained_surface_grant(self.surface(), self.epoch);
        let Some((expires, mut grant)) = retained else {
            return Ok(false);
        };
        let Some(remaining) = expires.checked_sub(now).filter(|left| *left > 0) else {
            return Ok(false);
        };
        grant["expires"] = clock
            .checked_add(remaining)
            .ok_or("grant expiry overflow")?
            .into();
        self.check_transport_authority()?;
        if self.killed || self.revision == 0 {
            return Ok(false);
        }
        // A session that no longer advertises the grant starts a new epoch.
        let Ok(grants) = self.checked_grants(&[grant], clock) else {
            return Ok(false);
        };
        self.grants = grants;
        self.stopped = false;
        Ok(true)
    }
    pub(super) fn install_capabilities(&mut self, body: &Value, now: u64) -> Result<()> {
        let revision = body["revision"].as_u64().ok_or("missing revision")?;
        let clock = body["clock"].as_u64().ok_or("missing clock")?;
        if revision <= self.revision || self.peer_clock.is_some_and(|old| clock < old) {
            return Err("capability revision/clock rollback".into());
        }
        let mut entries = BTreeSet::new();
        let mut operations: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut resources = BTreeSet::new();
        for entry in body["entries"].as_array().ok_or("missing entries")? {
            let name = entry["name"].as_str().ok_or("missing entry name")?;
            #[cfg(unix)]
            if self.native_mcp.is_some() && !matches!(name, "mcp.bridge" | "mcp.write") {
                return Err("non-MCP capability entry on native MCP link".into());
            }
            if matches!(name, "sim.gridbot" | "sim.cartpole")
                && self.binding.permitted_coglets.len() != 1
            {
                return Err("sandbox requires exactly one supervisor-bound pilot".into());
            }
            if !self.allows_ordinary_capability(name) {
                return Err("MCP capability requires native attachment".into());
            }
            if self.withholds(name) {
                return Err("extension entry unavailable at negotiated 0.1".into());
            }
            if !entries.insert(name) {
                return Err("duplicate capability entry".into());
            }
            let mut advertised = BTreeSet::new();
            for (field, direction) in [
                ("events", "event"),
                ("reads", "read"),
                ("actions", "action"),
            ] {
                for value in entry[field].as_array().ok_or("missing operation list")? {
                    let name = value.as_str().ok_or("invalid operation")?;
                    // The helper advertises its catalog independently of its
                    // grants. Only the grant snapshot conveys permissions.
                    #[cfg(unix)]
                    if self.native_mcp.is_some() && crate::native_mcp::mcp_operation(name).is_none()
                    {
                        return Err("non-MCP operation on native MCP link".into());
                    }
                    if !self.allows_ordinary_capability(name) {
                        return Err("MCP operation requires native attachment".into());
                    }
                    if self.withholds(name) {
                        return Err("extension operation unavailable at negotiated 0.1".into());
                    }
                    // Unsupported operations never gain authority. Fail closed rather
                    // than falling back to generic profile-map schema validation.
                    let (expected_entry, uri) = self.catalog.binding(name, direction)?;
                    if expected_entry != entry["name"] {
                        return Err("wrong catalog entry".into());
                    }
                    if self.catalog.single_owner(name) && self.binding.permitted_coglets.len() != 1
                    {
                        return Err("extension requires exactly one supervisor-bound owner".into());
                    }
                    if entry["schemas"][name] != uri {
                        return Err("untrusted schema URI".into());
                    }
                    advertised.insert(name.to_owned());
                    if !operations
                        .entry(name.to_owned())
                        .or_default()
                        .insert(direction.to_owned())
                    {
                        return Err("duplicate operation".into());
                    }
                }
            }
            if entry["schemas"]
                .as_object()
                .ok_or("missing schemas")?
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>()
                != advertised
            {
                return Err("schema keys differ from operations".into());
            }
            for resource in entry["exclusive"].as_array().ok_or("missing resources")? {
                let resource = resource.as_str().ok_or("invalid resource")?;
                #[cfg(unix)]
                if self.native_mcp.is_some() {
                    return Err("native MCP does not approve exclusive resources".into());
                }
                if self.withholds(resource) {
                    return Err("extension resource unavailable at negotiated 0.1".into());
                }
                let known = match name {
                    "expression.control" => resource == "display.face",
                    "speech.control" | "speech.session" => {
                        matches!(resource, "audio.mic" | "audio.speaker")
                    }
                    _ => self.catalog.resource_in_entry(name, resource),
                };
                if !known || !resources.insert(resource.to_owned()) {
                    return Err("unsupported/duplicate exclusive resource".into());
                }
            }
        }
        // Removal is legal only after the authoritative revoking grant snapshot.
        for grant in self.grants.values() {
            if grant["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| !operations.contains_key(v.as_str().unwrap()))
                || grant["resources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| !resources.contains(v.as_str().unwrap()))
            {
                return Err("capability removal before grant revocation".into());
            }
        }
        self.revision = revision;
        self.operations = operations;
        self.resources = resources;
        self.mapping = Some((now, clock));
        self.peer_clock = Some(clock);
        Ok(())
    }
    /// Every check a grant passes before this session may hold it.
    fn checked_grants(&self, entries: &[Value], clock: u64) -> Result<BTreeMap<String, Value>> {
        let mut grants = BTreeMap::new();
        let mut owners = BTreeSet::new();
        for grant in entries {
            let coglet = grant["coglet"].as_str().ok_or("missing coglet")?;
            if !self.binding.permitted_coglets.iter().any(|c| c == coglet)
                || grant["expires"].as_u64().ok_or("missing expiry")? <= clock
                || grants.insert(coglet.to_owned(), grant.clone()).is_some()
            {
                return Err("unbound, duplicate or expired grant".into());
            }
            let mut ops = BTreeSet::new();
            for value in grant["operations"].as_array().ok_or("missing operations")? {
                let op = value.as_str().ok_or("invalid operation")?;
                if !self.permits_transport_operation(op)
                    || !self.operations.contains_key(op)
                    || !ops.insert(op)
                {
                    return Err("unknown/duplicate grant operation".into());
                }
            }
            for value in grant["resources"].as_array().ok_or("missing resources")? {
                let resource = value.as_str().ok_or("invalid resource")?;
                if !self.resources.contains(resource) || !owners.insert(resource) {
                    return Err("unknown resource or duplicate owner".into());
                }
            }
        }
        Ok(grants)
    }
    pub(super) fn install_grants(&mut self, body: &Value, now: u64) -> Result<()> {
        let epoch = body["epoch"].as_u64().ok_or("missing epoch")?;
        let clock = self.surface_now(now)?;
        if self.revision == 0 || epoch <= self.epoch {
            return Err("grant epoch rollback or missing capabilities".into());
        }
        let entries = body["entries"].as_array().ok_or("missing entries")?;
        let grants = self.checked_grants(entries, clock)?;
        if let Some(service) = &self.service {
            let mut guard = service.lock().map_err(|_| "runtime service poisoned")?;
            self.check_transport_authority()?;
            guard.record_surface_epoch(self.surface(), epoch)?;
        }
        self.epoch = epoch;
        #[cfg(unix)]
        if self.is_native_mcp() {
            self.native_installed_grants = true;
        }
        self.grants = if self.killed { BTreeMap::new() } else { grants };
        // Local readiness is authority, not the peer's health claim.
        self.stopped = self.killed || self.grants.is_empty();
        self.expire_reads(now);
        Ok(())
    }
    #[cfg(feature = "native-engine")]
    pub(crate) fn execution_source(
        &self,
        coglet: &str,
        now: u64,
    ) -> Result<Option<ExecutionSourceLease>> {
        if self.stopped
            || self.killed
            || self.check_transport_authority().is_err()
            || self.surface_now(now).is_err()
        {
            return Ok(None);
        }
        let Some(grant) = self.grants.get(coglet) else {
            return Ok(None);
        };
        let remaining = grant["expires"]
            .as_u64()
            .ok_or("grant expiry")?
            .checked_sub(self.surface_now(now)?)
            .filter(|n| *n > 0);
        let Some(remaining) = remaining else {
            return Ok(None);
        };
        let until = now
            .checked_add(remaining)
            .ok_or("grant expiry overflow")?
            .min(
                self.last_received
                    .checked_add(3_000_000)
                    .ok_or("inactivity overflow")?,
            );
        let operations: BTreeSet<String> = self
            .operations
            .iter()
            .filter(|(op, directions)| {
                directions
                    .iter()
                    .all(|direction| self.authorize(coglet, op, direction, now).is_ok())
            })
            .map(|(op, _)| op.clone())
            .collect();
        let resources = grant["resources"]
            .as_array()
            .ok_or("grant resources")?
            .iter()
            .map(|r| {
                r.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "resource name".to_owned())
            })
            .collect::<Result<BTreeSet<_>>>()?;
        let reads = operations
            .iter()
            .filter(|op| self.operations[*op].contains("read"))
            .cloned()
            .collect();
        Ok(Some(ExecutionSourceLease {
            live: self.execution_live.clone(),
            #[cfg(unix)]
            native_mcp: self.native_mcp.clone(),
            pin: ExecutionSourcePin {
                surface: self.surface().into(),
                epoch: self.epoch,
                revision: self.revision,
                coglet: coglet.into(),
                operations,
                resources,
            },
            sampled_at: now,
            until,
            reads,
        }))
    }
    #[cfg(all(test, feature = "native-engine"))]
    pub(crate) fn execution_grants(
        &self,
        manifest: &Value,
        now: u64,
    ) -> Result<Option<Vec<String>>> {
        if self.stopped || self.killed || self.surface_now(now).is_err() {
            return Ok(None);
        }
        let coglet = manifest["id"].as_str().ok_or("manifest id")?;
        let Some(grant) = self.grants.get(coglet) else {
            return Ok(None);
        };
        let clock = self.surface_now(now)?;
        if grant["expires"].as_u64().ok_or("grant expiry")? <= clock {
            return Ok(None);
        }
        for resource in manifest["exclusive_outputs"]
            .as_array()
            .ok_or("exclusive outputs")?
        {
            if !grant["resources"]
                .as_array()
                .ok_or("resources")?
                .contains(resource)
            {
                return Ok(None);
            }
        }
        let allowed: Vec<String> = self
            .operations
            .iter()
            .filter_map(|(op, directions)| {
                directions
                    .iter()
                    .all(|direction| self.authorize(coglet, op, direction, now).is_ok())
                    .then_some(())
                    .map(|_| op.clone())
            })
            .collect();
        for op in manifest["required_capabilities"]
            .as_array()
            .ok_or("required capabilities")?
            .iter()
            .chain(
                manifest["subscriptions"]
                    .as_array()
                    .ok_or("subscriptions")?
                    .iter()
                    // Common terminal receipts are bound to an already admitted
                    // action, not separately advertised/granted capabilities
                    // (spec/capabilities/bindings.md). This does not authorize
                    // an adapter to publish arbitrary action.outcome events.
                    .filter(|op| op.as_str() != Some("action.outcome")),
            )
        {
            if !allowed.iter().any(|name| op == name) {
                return Ok(None);
            }
        }
        Ok(Some(allowed))
    }
    pub(crate) fn authorize(
        &self,
        coglet: &str,
        operation: &str,
        direction: &str,
        now: u64,
    ) -> Result<()> {
        self.check_transport_authority()?;
        if self.catalog.single_owner(operation) {
            self.check_single_owner(coglet)?;
        }
        let clock = self.surface_now(now)?;
        if self.stopped
            || self.killed
            || !self.permits_transport_operation(operation)
            || !self
                .operations
                .get(operation)
                .is_some_and(|directions| directions.contains(direction))
        {
            return Err("permission_denied: unavailable operation".into());
        }
        let grant = self
            .grants
            .get(coglet)
            .ok_or("permission_denied: missing grant")?;
        if grant["expires"].as_u64().unwrap() <= clock
            || !grant["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op == operation)
            || self.catalog.resources(operation).iter().any(|resource| {
                !grant["resources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r == resource)
            })
        {
            return Err("permission_denied: expired or insufficient grant".into());
        }
        Ok(())
    }
    /// Remaining local grant lifetime in the mapped runtime clock. The caller
    /// must anchor its monotonic cutoff BEFORE sampling `now`, so decoding,
    /// coordinator work and publication waits consume this allowance.
    #[cfg(feature = "device")]
    pub(crate) fn action_publication_remaining(
        &self,
        coglet: &str,
        operation: &str,
        now: u64,
    ) -> Result<u64> {
        self.authorize(coglet, operation, "action", now)?;
        self.grants
            .get(coglet)
            .and_then(|g| g["expires"].as_u64())
            .and_then(|expires| expires.checked_sub(self.surface_now(now).ok()?))
            .filter(|remaining| *remaining > 0)
            .ok_or("permission_denied: local action grant expired".into())
    }

    /// Calculate a NEW envelope only. Durable dispatch owns retry bytes; callers
    /// must not use this function to reconstruct an uncertain historical request.
    pub fn translate_action(&self, action: &Value, now: u64) -> Result<Value> {
        self.wire.validate("action", action)?;
        let op = action["capability"].as_str().ok_or("missing capability")?;
        if self.withholds(op) {
            return Err("permission_denied: extension unavailable at negotiated 0.1".into());
        }
        self.authorize(action["coglet"].as_str().unwrap(), op, "action", now)?;
        self.catalog.check(op, "action", false, &action["args"])?;
        if op == "speech.speak_chunk"
            && action["args"]["text"]
                .as_str()
                .is_some_and(|s| s.len() > 4_096)
        {
            return Err("speech text exceeds UTF-8 byte limit".into());
        }
        if op == "speech.work_result" && cbor(&action["args"]["value"])?.len() > 32_000 {
            return Err("speech work result exceeds encoded byte limit".into());
        }
        let remaining = action["deadline"]
            .as_u64()
            .unwrap()
            .checked_sub(now)
            .filter(|v| *v > 0)
            .ok_or("deadline_exceeded")?;
        if remaining > 60_000_000 {
            return Err("invalid_argument: deadline exceeds 60 seconds".into());
        }
        let deadline = self
            .surface_now(now)?
            .checked_add(remaining)
            .ok_or("deadline overflow")?;
        let mut mapped = action.clone();
        mapped["deadline"] = json!(deadline);
        let envelope = json!({"type":"act","body":{"grant_epoch":self.epoch,"action":mapped}});
        self.wire.validate("surface-message", &envelope)?;
        Ok(envelope)
    }
}
