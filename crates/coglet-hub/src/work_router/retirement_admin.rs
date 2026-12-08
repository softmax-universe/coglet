//! Trusted-host policy, never a delegation, execution grant or network API.
use super::*;

/// Owner-provisioned exact Work-to-native mapping. A current policy authorizes
/// administrative retirement only; it never expands the original Witness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkRetirementPolicy {
    pub uid: u32,
    pub actor: String,
    pub generation: u64,
    pub expires: u64,
    pub enabled: bool,
    pub native_hub: String,
    pub native_device: String,
    pub binding: WorkRetirementBinding,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalAdmin {
    pub local_admin: WorkRetirementPolicy,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum AdministrativeAuthority {
    Witness(WitnessPin),
    Local(Box<LocalAdmin>),
}
impl AdministrativeAuthority {
    pub(super) fn custodian<'a>(&'a self, link: &'a WorkLink) -> (&'a str, &'a str) {
        match self {
            Self::Witness(_) => (&link.witness.hub, &link.witness.device),
            Self::Local(p) => (&p.local_admin.native_hub, &p.local_admin.native_device),
        }
    }
    pub(super) fn authorize(
        &self,
        tx: &Transaction<'_>,
        link: &WorkLink,
        binding: &WorkRetirementBinding,
        unix_s: Option<u64>,
    ) -> Result<()> {
        match self {
            Self::Witness(pin) => authorize(tx, link, &pin.witness()?, unix_s),
            Self::Local(p) => {
                let p = &p.local_admin;
                let now = unix_s.ok_or(Error::Denied)?;
                if !p.enabled
                    || &p.binding != binding
                    || link.role != WorkRole::Executor
                    || link.private.is_some()
                    || link.witness.target != link.executor
                    || link.local_router != format!("hub:{}", p.native_hub)
                {
                    return Err(Error::Denied);
                }
                let saved: Option<String> = tx
                    .query_row(
                        "SELECT policy FROM work_retirement_policy WHERE request=?1",
                        [binding.request["request"].as_str().ok_or(Error::Denied)?],
                        |r| r.get(0),
                    )
                    .optional()?;
                let saved: WorkRetirementPolicy =
                    serde_json::from_str(&saved.ok_or(Error::Denied)?)?;
                if !saved.enabled
                    || now >= saved.expires
                    || saved.generation < p.generation
                    || saved.uid != p.uid
                    || saved.actor != p.actor
                    || saved.native_hub != p.native_hub
                    || saved.native_device != p.native_device
                    || saved.binding != p.binding
                {
                    return Err(Error::Denied);
                }
                check_link_witness(tx, link, None, unix_s)?;
                crate::peering::authorize_disclosure_in(
                    tx,
                    &inbound_pin(link, false),
                    &link.recv_actor,
                    link.recv_ticket.as_deref(),
                    None,
                    true,
                )
            }
        }
    }
}
impl Store {
    /// Trusted-local provisioning, like WorkLink pinning. Caller authenticates
    /// the owner UID; the CLI uses kernel euid plus protected state/config files.
    /// Disabled successors revoke; generation reuse/rollback is refused.
    pub fn work_router_set_retirement_policy(
        &mut self,
        owner_uid: u32,
        policy: &WorkRetirementPolicy,
        unix_s: Option<u64>,
    ) -> Result<()> {
        let now = unix_s.ok_or(Error::Denied)?;
        let hex = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if policy.uid != owner_uid
            || !hex(&policy.actor)
            || policy.generation == 0
            || policy.expires <= now
            || !hex(&policy.native_hub)
            || !hex(&policy.native_device)
        {
            return Err(Error::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = policy.binding.request["request"]
            .as_str()
            .ok_or(Error::Denied)?;
        let (body, witness, deadline, link) = retained_original(&tx, request)?;
        if body != policy.binding.request
            || witness != policy.binding.witness_digest
            || deadline != policy.binding.local_deadline
            || serde_json::to_value(&link)? != policy.binding.link
            || digest(&body)? != policy.binding.request_digest
            || digest(&policy.binding.link)? != policy.binding.link_digest
            || link.local_router != format!("hub:{}", policy.native_hub)
        {
            return Err(Error::Denied);
        }
        check_link_witness(&tx, &link, None, unix_s)?;
        let raw = serde_json::to_string(policy)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT policy FROM work_retirement_policy WHERE request=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = old {
            let prior: WorkRetirementPolicy = serde_json::from_str(&old)?;
            if prior == *policy {
                return Ok(());
            }
            if policy.generation <= prior.generation {
                return Err(Error::Denied);
            }
        }
        let n = tx.execute(
            "INSERT INTO work_retirement_policy(request,policy) VALUES(?1,?2)
             ON CONFLICT(request) DO UPDATE SET policy=excluded.policy",
            params![request, raw],
        )?;
        if n != 1 {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_router.retirement_policy","policy":policy}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Inspect exact authenticated mapping without appending any native barrier.
    /// Returned data is not proof and grants no authority.
    pub fn work_router_retirement_binding(
        &mut self,
        request: &str,
        admission: &WorkRetirementAdmission,
    ) -> Result<WorkRetirementBinding> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (body, witness, deadline, link) = retained_original(&tx, request)?;
        admission
            .bind_original_work(body, serde_json::to_value(link)?, witness, deadline)
            .map_err(|_| Error::Denied)
    }

    /// Current independently provisioned local admin authority, not manage.write.
    #[allow(clippy::too_many_arguments)]
    pub fn work_router_retire_unknown_local(
        &mut self,
        request: &str,
        owner_uid: u32,
        policy: &WorkRetirementPolicy,
        reason: &str,
        handler: &DeviceHandler,
        admission: &WorkRetirementAdmission,
        unix_s: impl FnMut() -> Option<u64>,
    ) -> Result<Value> {
        if owner_uid != policy.uid {
            return Err(Error::Denied);
        }
        self.retire_unknown_authorized(
            request,
            AdministrativeAuthority::Local(Box::new(LocalAdmin {
                local_admin: policy.clone(),
            })),
            reason,
            handler,
            admission,
            unix_s,
        )
    }
}
