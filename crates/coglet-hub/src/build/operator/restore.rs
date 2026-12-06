//! Fresh trusted-local permission for the Kernel-selected retained LKG only.
//! This is not admission, a gate result, or a caller-selected rollback command.
use super::*;

/// Protected embedding configuration, never an operator request. `scope.base`
/// is the CURRENT failed tree (not the stable build's historical install base).
/// Exact scope/files authenticate identity, not semantic state compatibility.
/// A separate explicit protected reverse-state decision is mandatory.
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

/// Non-deserializable, rollback-only authority. Kernel's retained-LKG provenance,
/// current receiver basis, generation allocation and signed-byte CAS remain the
/// selection/custody boundary. No method on this type supplies another commit.
pub struct RetainedRestoreAuthority {
    manifest_admission: Option<Arc<coglet_runtime::InstalledManifestAdmission>>,
    pin: RetainedRestorePin,
    build: QualifiedBuild,
    epoch: Arc<AuthorityEpoch>,
    clock: Arc<ObservationClock>,
    issued_at_ms: u64,
}
impl Operator {
    /// Authenticate an actual qualified stable rebuild for this Operator's failed
    /// candidate. Protected compatibility permission cannot extend the original
    /// actor/ticket/epoch/expiry or reset the shared clock's sticky uncertainty.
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
            || pin.scope != build.scope
            || pin.scope.base.as_ref() == Some(&pin.scope.candidate)
            || self.epoch.current()? != pin.epoch
        {
            return Err(Error::Denied);
        }
        // A promotion's forward review cannot authorize the inverse transition.
        pin.state_preservation
            .as_ref()
            .ok_or(Error::Denied)?
            .check(&pin.scope)?;
        let issued_at_ms = self.clock.now()?;
        if issued_at_ms >= pin.expires_at_ms {
            return Err(Error::Denied);
        }
        Ok(RetainedRestoreAuthority {
            manifest_admission: None,
            pin,
            build,
            epoch: self.epoch.clone(),
            clock: self.clock.clone(),
            issued_at_ms,
        })
    }
}
impl RetainedRestoreAuthority {
    /// Authenticate the original protected restore reader before disclosure of
    /// the CURRENT failed basis. The forward Operator remains pinned to its
    /// original pre-promotion base and cannot be repurposed as this reader.
    /// This shares the original failing Operator's clock/epoch/expiry; it issues
    /// no replacement authority and performs no report-based reconstruction.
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

    /// Attach once to the ORIGINAL authority, preserving its clock, epoch,
    /// consent challenge and expiry. Trusted-local in-process embedding only.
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
        if self.manifest_admission.is_some() {
            return Err(Error::Denied);
        }
        self.manifest_admission = Some(admission);
        Ok(())
    }
    fn current(&self) -> Result<u64> {
        let now = self.clock.now()?;
        if now < self.issued_at_ms
            || now >= self.pin.expires_at_ms
            || self.epoch.current()? != self.pin.epoch
        {
            return Err(Error::Denied);
        }
        Ok(now)
    }
    fn binding(&self, b: &GateBinding, allow_empty_wasm: bool) -> Result<()> {
        self.current()?;
        let s = &self.build.scope;
        if b.coglet != s.coglet
            || b.repo != s.repo
            || b.candidate != s.candidate
            || b.base != s.base
            || b.policy_revision != s.policy_revision
            || !(b.wasm_sha256 == s.wasm_sha256 || allow_empty_wasm && b.wasm_sha256.is_empty())
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl GateAuthority for RetainedRestoreAuthority {
    fn verify(&self, _: &GateReport, _: &GateBinding) -> Result<()> {
        // A permission to restore never qualifies a proposal or rearms a gate.
        Err(Error::Denied)
    }
}
impl PromotionAuthority for RetainedRestoreAuthority {
    fn installed_manifest(
        &self,
        binding: &GateBinding,
    ) -> Result<Arc<coglet_runtime::InstalledManifestAdmission>> {
        self.binding(binding, false)?;
        let admission = self.manifest_admission.as_ref().ok_or(Error::Denied)?;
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
    fn approval(&self, _: &PromotionCaller, _: &GateBinding, _: &str, _: &str) -> Result<()> {
        Err(Error::Denied)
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
