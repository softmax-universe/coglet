//! ADR-0047 `local-2` observation authority. Every method here intersects the
//! protected local policy, enrollment, registration/device binding, peer grant,
//! delegation and the ORIGINAL actor's non-ticket scope, with a trusted clock,
//! under the same boundary fence as dispatch. Store primitives never authorize.
use super::*;
use crate::operator::{
    PeerIdentity, Request,
    private::{ObservationAdmission, ObservationBasis},
    service::{ObservationPolicy, common_error},
};
use coglet_proto::authority::Scope;

impl State {
    /// Fresh authorization; the returned basis is what admission pins and what
    /// every later recheck must equal exactly.
    fn observe_basis(
        &self,
        policy: &ObservationPolicy,
        request: &Request,
    ) -> Result<ObservationBasis> {
        let v = request.value();
        let op = v["op"].as_str().ok_or(Error::Invalid)?;
        let p = &v["params"];
        let device = p["device"].as_str().ok_or(Error::Invalid)?;
        let target = p["target"].as_str().ok_or(Error::Invalid)?;
        // Unknown and foreign mappings are indistinguishable: Denied.
        let mapping = policy.mapping(device, target).ok_or(Error::Denied)?;
        let digest = policy.mapping_digest(mapping);
        let active: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM operator_observation_policy WHERE uid=?1 AND device=?2 AND target=?3 AND digest=?4)",
            params![policy.uid, device, target, digest], |r| r.get(0),
        )?;
        if !active {
            return Err(Error::Denied);
        }
        match op {
            "manage.read" => {
                let path = p["read"]["path"].as_str().ok_or(Error::Invalid)?;
                if !mapping.read_paths.iter().any(|allowed| allowed == path) {
                    return Err(Error::Denied);
                }
            }
            "manage.tail_log" if mapping.tail => {}
            _ => return Err(Error::Denied),
        }
        // Indeterminate authority is not evidence of revocation. Deny without
        // destroying a committed original when trusted time is unavailable.
        let now = (self.clock)().ok_or(Error::Authority(AuthorityError::Storage))?;
        if now >= mapping.max_expires_unix_s {
            return Err(Error::Denied);
        }
        let peer: EndpointId = device.parse().map_err(|_| Error::Invalid)?;
        let enrolled: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
            [peer.to_string()],
            |r| r.get(0),
        )?;
        if !enrolled {
            return Err(Error::Authority(AuthorityError::Unauthenticated));
        }
        // Registration/device binding + peer grant + delegation, as for sagas.
        let registration = self.registration(target)?;
        if registration.device != device {
            return Err(Error::Denied);
        }
        self.authority.authorize(
            peer,
            op,
            Some(target),
            Some(now),
            registration.grant_generation,
        )?;
        let generation = registration.delegation["statement"]["generation"]
            .as_u64()
            .ok_or(Error::Denied)?;
        let sampled = std::cell::Cell::new(None);
        let authorization = self.authority.authorize_delegation(
            self.hub,
            peer,
            target,
            op,
            || {
                let n = (self.clock)();
                sampled.set(Some(n));
                n
            },
            generation,
        );
        // A failed signature/lookup may not sample time at all. In either case,
        // never classify missing trusted time as positive evidence for deletion.
        let fresh = sampled
            .get()
            .unwrap_or_else(|| (self.clock)())
            .ok_or(Error::Authority(AuthorityError::Storage))?;
        authorization?;
        self.authority.authorize(
            peer,
            op,
            Some(target),
            Some(fresh),
            registration.grant_generation,
        )?;
        if fresh >= mapping.max_expires_unix_s {
            return Err(Error::Denied);
        }
        let grant = Grant {
            method: op.into(),
            target: Some(target.into()),
            expires: 0,
            generation: registration.grant_generation,
        };
        // The ORIGINAL local actor, never ticketed, never the router actor.
        self.authority.authorize_scope(
            peer,
            &Scope {
                actor: policy.actor.clone(),
                ticket: None,
            },
            &grant,
            Some(fresh),
        )?;
        Ok(ObservationBasis {
            actor: policy.actor.clone(),
            grant_generation: registration.grant_generation,
            delegation_generation: registration.delegation["statement"]["generation"]
                .as_u64()
                .ok_or(Error::Denied)?,
            policy_sha256: policy.mapping_digest(mapping),
            monotonic_epoch: self.epoch.clone(),
        })
    }
    fn mono_ms(&self) -> u64 {
        u64::try_from((self.elapsed)().as_millis()).unwrap_or(u64::MAX)
    }
    /// Recheck against ORIGINAL pins. Lost authority purges active private
    /// bytes for the exact device/target in the same locked section, then denies.
    fn observe_recheck(
        &mut self,
        peer: PeerIdentity,
        policy: &ObservationPolicy,
        request: &Request,
        admission: &ObservationAdmission,
    ) -> Result<()> {
        let now = self.observe_basis(policy, request);
        // The monotonic epoch only governs deadlines; authority identity does not
        // depend on it (a retry of a restart-terminalized original is not denied).
        match now {
            Ok(b) => {
                let mut pinned = admission.basis.clone();
                pinned.monotonic_epoch = b.monotonic_epoch.clone();
                if b == pinned {
                    return Ok(());
                }
            }
            Err(
                Error::Denied
                | Error::Authority(
                    AuthorityError::PermissionDenied | AuthorityError::Unauthenticated,
                ),
            ) => {}
            // Storage/encoding/time uncertainty is not proof of revocation.
            Err(e) => return Err(e),
        }
        // Retire this ORIGINAL only. A stale row must never destroy a newer
        // observation with a different, still-valid authority basis.
        self.store.attach_purge_original(peer.uid, request)?;
        Err(Error::Denied)
    }
}

fn denial(request: &Request) -> Value {
    json!({"version":"local-2","operation_id":request.value()["operation_id"],
        "op":request.value()["op"],"receipt":null,"result":null,"error":common_error(&Error::Denied)})
}

impl Kernel {
    /// Trusted startup: install the exact non-ticket local scopes named by the
    /// protected policy (insert-only; an identical existing scope is accepted,
    /// never replaced). Peer enrollment and grants are NOT created here: they
    /// stay an independent intersection at every check.
    pub async fn provision_observation(&self, policy: Arc<ObservationPolicy>) -> Result<()> {
        policy.validate(policy.uid)?;
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let now = (s.clock)().ok_or(Error::Denied)?;
            for m in &policy.mappings {
                let peer: EndpointId = m.device.parse().map_err(|_| Error::Invalid)?;
                let registration = s.registration(&m.target)?;
                if registration.device != m.device {
                    return Err(Error::Denied);
                }
                let scope = Scope {
                    actor: policy.actor.clone(),
                    ticket: None,
                };
                let methods = [
                    (!m.read_paths.is_empty()).then_some("manage.read"),
                    m.tail.then_some("manage.tail_log"),
                ];
                for method in methods.into_iter().flatten() {
                    let grant = Grant {
                        method: method.into(),
                        target: Some(m.target.clone()),
                        expires: m.max_expires_unix_s,
                        generation: registration.grant_generation,
                    };
                    if s.authority
                        .provision_scope_at(peer, &scope, &grant, Some(now))
                        .is_err()
                        && s.authority
                            .authorize_scope(peer, &scope, &grant, Some(now))
                            .is_err()
                    {
                        // Conflicting or unauthorized pre-existing scope.
                        return Err(Error::Denied);
                    }
                }
            }
            // Policy retirement and private deletion share ONE commit. Old
            // Service instances cannot reauthorize against their retired digest.
            let tx = s
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let old: Vec<(String, String, String)> = {
                let mut q = tx.prepare(
                    "SELECT device,target,digest FROM operator_observation_policy WHERE uid=?1",
                )?;
                q.query_map([policy.uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for (device, target, digest) in old {
                if policy
                    .mapping(&device, &target)
                    .is_none_or(|m| policy.mapping_digest(m) != digest)
                {
                    crate::operator::private::attach_purge_in(
                        &tx,
                        policy.uid,
                        &device,
                        Some(&target),
                    )?;
                }
            }
            tx.execute(
                "DELETE FROM operator_observation_policy WHERE uid=?1",
                [policy.uid],
            )?;
            for m in &policy.mappings {
                tx.execute(
                    "INSERT INTO operator_observation_policy VALUES(?1,?2,?3,?4)",
                    params![policy.uid, m.device, m.target, policy.mapping_digest(m)],
                )?;
            }
            tx.commit()?;
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        })
        .await
    }
    /// Trusted host-local removal of all observation mappings for this service
    /// UID. No socket operation can call this. Purge and retirement are atomic.
    pub async fn retire_observation_policy(&self, uid: u32) -> Result<()> {
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let tx = s
                .store
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mappings: Vec<(String, String)> = {
                let mut q = tx.prepare(
                    "SELECT device,target FROM operator_observation_policy WHERE uid=?1",
                )?;
                q.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for (device, target) in mappings {
                crate::operator::private::attach_purge_in(&tx, uid, &device, Some(&target))?;
            }
            tx.execute(
                "DELETE FROM operator_observation_policy WHERE uid=?1",
                [uid],
            )?;
            tx.commit()?;
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        })
        .await
    }
    /// Authority/revocation change notifications for in-flight observation workers.
    pub(crate) fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changed.subscribe()
    }
    /// Existing original admission (if any). A changed intent conflicts.
    pub(crate) async fn observe_known(
        &self,
        peer: PeerIdentity,
        request: Request,
    ) -> Result<Option<ObservationAdmission>> {
        self.work(
            move |s| match s.store.attach_admission(peer.uid, &request) {
                Ok(a) => Ok(Some(a)),
                Err(Error::Denied) => Ok(None),
                Err(e) => Err(e),
            },
        )
        .await
    }
    /// Authorization precedes capacity disclosure; admission repeats this check
    /// under its fence before consuming any ID.
    pub(crate) async fn observe_preflight(
        &self,
        request: Request,
        policy: Arc<ObservationPolicy>,
    ) -> Result<()> {
        self.work(move |s| s.observe_basis(&policy, &request).map(|_| ()))
            .await
    }
    /// Fresh authorization, then one atomic admission (ID+quota+pins+deadline).
    pub(crate) async fn observe_admit(
        &self,
        peer: PeerIdentity,
        request: Request,
        policy: Arc<ObservationPolicy>,
    ) -> Result<Value> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            let device: EndpointId = request.value()["params"]["device"]
                .as_str()
                .ok_or(Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?;
            if fence.revoked.contains(&device) {
                return Err(Error::Denied);
            }
            let basis = s.observe_basis(&policy, &request)?;
            let now = s.mono_ms();
            s.store
                .attach_admit(peer, &request, &basis, now, policy.quota_bytes)
        })
        .await
    }
    /// Recheck authority and remaining deadline immediately before dispatch or
    /// credit. Returns the whole remaining milliseconds the worker may use.
    pub(crate) async fn observe_remaining(
        &self,
        peer: PeerIdentity,
        request: Request,
        policy: Arc<ObservationPolicy>,
    ) -> Result<std::result::Result<u64, Error>> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            let admission = s.store.attach_admission(peer.uid, &request)?;
            let device: EndpointId = request.value()["params"]["device"]
                .as_str()
                .ok_or(Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?;
            if fence.revoked.contains(&device) {
                s.store.attach_purge_original(peer.uid, &request)?;
                return Ok(Err(Error::Denied));
            }
            if let Err(e) = s.observe_recheck(peer, &policy, &request, &admission) {
                return Ok(Err(e));
            }
            let now = s.mono_ms();
            if admission.basis.monotonic_epoch != s.epoch || now < admission.admitted_ms {
                return Ok(Err(Error::Invalid)); // unprovable deadline, not expiry
            }
            Ok(match admission.remaining_ms(&s.epoch, now) {
                Some(n) => Ok(n),
                None => Err(Error::Full),
            })
        })
        .await
    }
    /// Commit only if ORIGINAL authority still holds and local expiry has not won.
    pub(crate) async fn observe_commit(
        &self,
        peer: PeerIdentity,
        request: Request,
        policy: Arc<ObservationPolicy>,
        result: Value,
    ) -> Result<std::result::Result<Value, Error>> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let admission = s.store.attach_admission(peer.uid, &request)?;
            if let Err(e) = s.observe_recheck(peer, &policy, &request, &admission) {
                return Ok(Err(e));
            }
            let now = s.mono_ms();
            if admission.basis.monotonic_epoch != s.epoch || now < admission.admitted_ms {
                return Ok(Err(Error::Invalid));
            }
            if admission.remaining_ms(&s.epoch, now).is_none_or(|n| n == 0) {
                return Ok(Err(Error::Full));
            }
            s.store.attach_commit(peer.uid, &request, result).map(Ok)
        })
        .await
    }
    /// Local terminal failure with code/retryable only.
    pub(crate) async fn observe_fail(
        &self,
        peer: PeerIdentity,
        request: Request,
        error: Value,
    ) -> Result<Value> {
        self.work(move |s| s.store.attach_fail(peer.uid, &request, error))
            .await
    }
    /// Disclosure gate: freshly reauthorize against ORIGINAL pins immediately
    /// before returning any cached private bytes, including retries.
    pub(crate) async fn observe_disclose(
        &self,
        peer: PeerIdentity,
        request: Request,
        policy: Arc<ObservationPolicy>,
    ) -> Result<Value> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let admission = s.store.attach_admission(peer.uid, &request)?;
            if s.observe_recheck(peer, &policy, &request, &admission)
                .is_err()
            {
                return Ok(denial(&request));
            }
            match s.store.attach_retrieve(peer.uid, &request) {
                Ok(v) => Ok(v),
                Err(Error::Denied) => Ok(denial(&request)), // purged/tombstoned
                Err(e) => Err(e),
            }
        })
        .await
    }
    /// Unfinished work from a prior monotonic epoch cannot be resampled or given
    /// a fresh deadline: terminalize every such original as failed unavailable.
    pub(crate) async fn observe_recover(&self, uid: u32) -> Result<u64> {
        self.work(move |s| {
            let rows: Vec<(String, String, Vec<u8>)> = {
                let mut q = s.store.db.prepare(
                    "SELECT o.id,o.admission,p.intent FROM operator_observations o \
                     JOIN operator_operations p ON p.uid=o.uid AND p.id=o.id \
                     WHERE o.uid=?1 AND json_extract(p.response,'$.receipt.state')='queued'",
                )?;
                q.query_map([uid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get::<_, Vec<u8>>(2)?))
                })?
                .collect::<std::result::Result<_, _>>()?
            };
            let mut n = 0;
            for (_id, admission, intent) in rows {
                let admission: ObservationAdmission = serde_json::from_str(&admission)?;
                if admission.basis.monotonic_epoch == s.epoch {
                    continue;
                }
                let mut value = coglet_proto::wire::decode(&intent).map_err(|_| Error::Invalid)?;
                value["timeout_ms"] = json!(admission.first_timeout_ms);
                let request = Request::parse(&serde_json::to_vec(&value)?)?;
                s.store.attach_fail(
                    uid,
                    &request,
                    json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}}),
                )?;
                n += 1;
            }
            Ok(n)
        })
        .await
    }
}
