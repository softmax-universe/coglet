//! Original Optimizer permission for Kernel-selected retained code, not a gate.
use super::*;

pub(super) fn check_manifest_scope(
    a: &coglet_runtime::InstalledManifestAdmission,
    b: &QualifiedBuild,
    actor: &str,
    ticket: Option<&TicketLink>,
) -> Result<()> {
    let basis = a.basis();
    if b.scope.base.as_deref() != Some(basis.tree())
        || b.scope.coglet != basis.target()
        || b.scope.candidate != a.tree()
        || &b.files != a.files()
        || basis.reader().actor != actor
        || basis.reader().ticket.as_deref() != ticket.map(|t| t.ticket_id.as_str())
    {
        return Err(Error::Denied);
    }
    Ok(())
}

/// Protected reverse transition, never deserialized from a rollback request.
/// ```compile_fail
/// let _: coglet_hub::build::operator::RetainedRestorePin =
///     serde_json::from_value(serde_json::json!({})).unwrap();
/// ```
#[derive(Clone, Debug)]
pub struct RetainedRestorePin {
    pub uid: u32,
    pub actor: String,
    pub scope: BuildScope,
    pub state_preservation: Option<PrivateStateReview>,
    pub ticket: Option<TicketLink>,
    pub epoch: u64,
    pub expires_at_ms: u64,
}
pub struct RetainedRestoreAuthority {
    pin: RetainedRestorePin,
    build: QualifiedBuild,
    epoch: Arc<AuthorityEpoch>,
    clock: Arc<ObservationClock>,
    manifest: Option<Arc<coglet_runtime::InstalledManifestAdmission>>,
}
impl Operator {
    /// Share the original clock/epoch/expiry; never reconstruct authority from reports.
    pub fn retained_restore_authority(
        &self,
        store: &Store,
        peer: &tokio::net::UnixStream,
        pin: RetainedRestorePin,
        build: QualifiedBuild,
    ) -> Result<RetainedRestoreAuthority> {
        if !self.epoch.same_store(store)
            || peer.peer_cred().map_err(|_| Error::Denied)?.uid() != pin.uid
            || pin.uid != self.pin.uid
            || pin.actor != self.pin.actor
            || pin.ticket != self.pin.ticket
            || pin.epoch != self.pin.epoch
            || pin.expires_at_ms > self.pin.expires_at_ms
            || pin.scope.coglet != self.pin.scope.coglet
            || pin.scope.repo != self.pin.scope.repo
            || pin.scope.policy_revision != self.pin.scope.policy_revision
            || pin.scope.base.as_ref() != Some(&self.pin.scope.candidate)
            || self.pin.scope.base.as_ref() != Some(&pin.scope.candidate)
            || pin.scope != build.scope
            || pin.scope.base.as_ref() == Some(&pin.scope.candidate)
        {
            return Err(Error::Denied);
        }
        pin.state_preservation
            .as_ref()
            .ok_or(Error::Denied)?
            .check(&pin.scope)?;
        let authority = RetainedRestoreAuthority {
            pin,
            build,
            epoch: self.epoch.clone(),
            clock: self.clock.clone(),
            manifest: None,
        };
        authority.current()?;
        Ok(authority)
    }
}
impl RetainedRestoreAuthority {
    fn current(&self) -> Result<u64> {
        let now = self.clock.now()?;
        if now >= self.pin.expires_at_ms || self.epoch.current()? != self.pin.epoch {
            return Err(Error::Denied);
        }
        Ok(now)
    }
    /// The forward Operator stays pinned to its original base. Read the failed
    /// CURRENT basis under this separately authenticated reverse permission.
    pub async fn installed_basis(
        &self,
        peer: &tokio::net::UnixStream,
        handler: &coglet_runtime::DeviceHandler,
    ) -> Result<coglet_runtime::InstalledPatchBasis> {
        self.current()?;
        if peer.peer_cred().map_err(|_| Error::Denied)?.uid() != self.pin.uid {
            return Err(Error::Denied);
        }
        let reader = coglet_proto::authority::Scope {
            actor: self.pin.actor.clone(),
            ticket: self.pin.ticket.as_ref().map(|t| t.ticket_id.clone()),
        };
        let basis = handler
            .installed_patch_basis(&self.pin.scope.coglet, &reader)
            .await
            .map_err(|_| Error::Denied)?;
        self.current()?;
        if self.pin.scope.base.as_deref() != Some(basis.tree()) {
            return Err(Error::Denied);
        }
        Ok(basis)
    }
    pub fn attach_installed_manifest(
        &mut self,
        admission: Arc<coglet_runtime::InstalledManifestAdmission>,
    ) -> Result<()> {
        self.current()?;
        check_manifest_scope(
            &admission,
            &self.build,
            &self.pin.actor,
            self.pin.ticket.as_ref(),
        )?;
        if self.manifest.is_some() {
            return Err(Error::Denied);
        }
        self.manifest = Some(admission);
        Ok(())
    }
    fn binding(&self, b: &GateBinding, allow_empty: bool) -> Result<()> {
        self.current()?;
        let s = &self.build.scope;
        if b.coglet != s.coglet
            || b.repo != s.repo
            || b.candidate != s.candidate
            || b.base != s.base
            || b.policy_revision != s.policy_revision
            || !(b.wasm_sha256 == s.wasm_sha256 || allow_empty && b.wasm_sha256.is_empty())
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl GateAuthority for RetainedRestoreAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> Result<()> {
        Err(Error::Denied)
    }
}
impl PromotionAuthority for RetainedRestoreAuthority {
    fn installed_manifest(
        &self,
        b: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        self.binding(b, false)?;
        let admission = self.manifest.as_ref().ok_or(Error::Denied)?;
        check_manifest_scope(
            admission,
            &self.build,
            &self.pin.actor,
            self.pin.ticket.as_ref(),
        )?;
        Ok(admission.clone())
    }
    fn now_ms(&self) -> Result<u64> {
        self.current()
    }
    fn authorize(&self, caller: &PromotionCaller, target: &str, operation: &str) -> Result<String> {
        self.current()?;
        if caller.actor != self.pin.actor
            || caller.ticket != self.pin.ticket
            || target != self.pin.scope.coglet
            || operation != "rollback"
        {
            return Err(Error::Denied);
        }
        Ok(format!("operator-restore:{}", self.pin.epoch))
    }
    fn built_candidate(&self, b: &GateBinding) -> Result<BuiltCandidate> {
        self.binding(b, true)?;
        Ok(BuiltCandidate {
            wasm_sha256: self.build.scope.wasm_sha256.clone(),
            signature_ref: format!("r3:{}", self.build.scope.r3_evidence_sha256),
        })
    }
    fn compatibility(&self, b: &GateBinding, built: &BuiltCandidate) -> Result<()> {
        self.binding(b, false)?;
        self.pin
            .state_preservation
            .as_ref()
            .ok_or(Error::Denied)?
            .check(&self.build.scope)?;
        if self.built_candidate(b)? != *built {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn executable_policy(
        &self,
        b: &GateBinding,
        built: &BuiltCandidate,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.compatibility(b, built)?;
        if files != &self.build.files {
            return Err(Error::Denied);
        }
        coglet_proto::manage_code::validate_code(files, 64 * 1024 * 1024).map_err(|_| Error::Denied)
    }
    fn approval(&self, _: &PromotionCaller, _: &GateBinding, _: &str, _: &str) -> Result<()> {
        Err(Error::Denied)
    }
    fn ticket(
        &self,
        _: &PromotionCaller,
        _: &GateBinding,
        _: &TicketLink,
        _: &Value,
        _: &BuiltCandidate,
    ) -> Result<TicketRules> {
        Err(Error::Denied)
    }
}
