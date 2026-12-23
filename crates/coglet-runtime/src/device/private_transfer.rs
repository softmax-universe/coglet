//! ADR-0038 local administrator APIs on the existing receiver handler. There is
//! no network method: the operator carries router-signed artifacts here, and
//! the durable binding lives in each target's existing WAL (`private_binding`).
//! Everything fails closed with a bare `permission_denied` (no ownership or
//! existence detail) unless an exact current binding says otherwise.
use super::*;
use coglet_proto::private_ownership::{Ack, Commit, Preparation, Role, Terms};
use std::time::Duration;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

pub use crate::execution::{PrivateState, PrivateStatus};

/// Upper bound on waiting for in-flight private publications to finish before
/// an acknowledgment may be signed. On expiry the durable fence stays and the
/// identical preparation can be retried; there is no rollback.
const DRAIN: Duration = Duration::from_secs(5);

fn deny() -> String {
    "permission_denied".into()
}

fn valid_source(source: &str) -> bool {
    source.strip_prefix("surface:").is_some_and(|id| {
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Short per-poll publication fence. Holding it blocks `prepare` from
/// acknowledging; it must be dropped when a transport poll returns Pending or
/// completes. It proves nothing by itself: call
/// [`DeviceHandler::recheck_private_export`] immediately before disclosure.
#[derive(Debug)]
pub struct PrivateExportPermit {
    _fence: OwnedRwLockReadGuard<()>,
    instance: String,
    target: String,
    source: String,
    kind: String,
    actor: String,
    epoch: u64,
    revision: u64,
}
impl PrivateExportPermit {
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn kind(&self) -> &str {
        &self.kind
    }
    /// Owner epoch this permit was captured under.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

pub(super) fn new_fences(
    targets: &BTreeMap<String, TargetPin>,
) -> BTreeMap<String, Arc<RwLock<()>>> {
    targets
        .keys()
        .map(|id| (id.clone(), Arc::new(RwLock::new(()))))
        .collect()
}

impl DeviceHandler {
    /// Trusted-local original event admission. Call from a blocking context with
    /// the original live SurfaceSession; no RPC or fixture callback is involved.
    /// The existing publication fence and coordinator mutex remain held through
    /// current ownership/grant validation and the joined durable WAL commit.
    pub fn admit_private_ingress(
        &self,
        target: &str,
        session: &crate::SurfaceSession,
        context: crate::PrivateIngressContext,
    ) -> Result<crate::PrivateIngressReceipt> {
        let _fence = self
            .private_fence(target)
            .ok_or_else(deny)?
            .try_read_owned()
            .map_err(|_| deny())?;
        let service = self.private_service(target)?;
        let mut service = service.lock().map_err(|_| "unavailable")?;
        // Surface authority uses the original coordinator's logical microseconds,
        // not the device Authority's Unix-seconds clock.
        let now = service.supervised_now()?;
        service.admit_private_ingress(session, context, now)
    }

    fn private_service(&self, target: &str) -> Result<Arc<Mutex<RuntimeService>>> {
        self.pin(target).map_err(|_| deny())?;
        // Not installed (no WAL) means no binding can exist: deny.
        let setup = self.original_setup(target)?.ok_or_else(deny)?;
        self.open_service(target, &setup)
    }

    async fn private_blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&DeviceHandler) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let handler = self.clone();
        tokio::task::spawn_blocking(move || work(&handler))
            .await
            .map_err(|_| "unavailable".to_owned())?
    }

    /// Local roles of this runtime in `terms`, each re-pinned against the
    /// CURRENT local policy: the router pin, a hosted target pin and its exact
    /// delegation generation. Nothing is taken from the artifact alone.
    fn private_roles(&self, terms: &Terms) -> Result<Vec<(Role, String)>> {
        if terms.router != self.inner.config.hub.to_string() || !valid_source(&terms.source) {
            return Err(deny());
        }
        let roles = terms.roles_of(&self.inner.config.device.to_string());
        if roles.is_empty() {
            return Err(deny());
        }
        roles
            .into_iter()
            .map(|role| {
                let coglet = terms.coglet(role);
                let pin = self.pin(coglet).map_err(|_| deny())?;
                if pin.delegation_generation != terms.delegation_generation(role) {
                    return Err(deny());
                }
                Ok((role, coglet.to_owned()))
            })
            .collect()
    }

    /// Explicitly provision the initial owner pin (epoch one) for `source`.
    /// Only for an ABSENT binding; a fenced/tombstoned/existing binding is never
    /// replaced (identical retry is a no-op). Durable before first export.
    pub async fn provision_private_owner(
        &self,
        target: &str,
        source: &str,
        kinds: Vec<String>,
        actors: BTreeSet<String>,
    ) -> Result<()> {
        if !valid_source(source) {
            return Err("invalid_argument: source".into());
        }
        let (target, source) = (target.to_owned(), source.to_owned());
        self.private_blocking(move |h| {
            h.private_service(&target)?
                .lock()
                .map_err(|_| "unavailable")?
                .private_provision_owner(&source, kinds, actors)
        })
        .await
    }

    /// A retained ingress grant outlives its process only while the host still
    /// maps it: discard all of them except `keep`'s `(target, source)`.
    pub async fn revoke_retained_ingress(&self, keep: Option<(String, String)>) -> Result<()> {
        self.private_blocking(move |h| {
            for target in h.inner.config.targets.keys() {
                let Some(setup) = h.original_setup(target)? else {
                    continue;
                };
                let keep = keep.as_ref().filter(|(t, _)| t == target);
                h.open_service(target, &setup)?
                    .lock()
                    .map_err(|_| "unavailable")?
                    .revoke_retained_grants(keep.map(|(_, source)| source.as_str()))?;
            }
            Ok(())
        })
        .await
    }

    /// Explicitly pin that `target` is NOT the owner of `source` at the known
    /// `epoch`. A transfer's new owner must hold such a pin (or a revoked
    /// tombstone) before it can prepare.
    pub async fn provision_private_observer(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
    ) -> Result<()> {
        if !valid_source(source) {
            return Err("invalid_argument: source".into());
        }
        let (target, source) = (target.to_owned(), source.to_owned());
        self.private_blocking(move |h| {
            h.private_service(&target)?
                .lock()
                .map_err(|_| "unavailable")?
                .private_provision_observer(&source, epoch)
        })
        .await
    }

    /// Trusted-local binding of an authenticated actor to the CURRENT owner
    /// epoch. Never derived from an asserted actor, subscription or delegation.
    pub async fn bind_private_actor(
        &self,
        target: &str,
        source: &str,
        epoch: u64,
        actor: &str,
    ) -> Result<()> {
        let (target, source, actor) = (target.to_owned(), source.to_owned(), actor.to_owned());
        self.private_blocking(move |h| {
            h.private_service(&target)?
                .lock()
                .map_err(|_| "unavailable")?
                .private_bind_actor(&source, epoch, &actor)
        })
        .await
    }

    /// Revoke one actor binding. Waits for in-flight publications by that
    /// target's fence before returning.
    pub async fn unbind_private_actor(
        &self,
        target: &str,
        source: &str,
        actor: &str,
    ) -> Result<()> {
        let (t, s, a) = (target.to_owned(), source.to_owned(), actor.to_owned());
        self.private_blocking(move |h| {
            h.private_service(&t)?
                .lock()
                .map_err(|_| "unavailable")?
                .private_unbind_actor(&s, &a)
        })
        .await?;
        self.drain_private_fence(target).await
    }

    async fn drain_private_fence(&self, target: &str) -> Result<()> {
        // The durable change is already committed, so any new publication poll
        // is refused. Cancel every registered transport (reset before release)
        // and wait for each to drop, THEN wait out in-flight poll guards.
        self.cancel_private_publications(target, DRAIN).await?;
        let fence = self.private_fence(target).ok_or_else(deny)?;
        let guard = tokio::time::timeout(DRAIN, fence.write_owned())
            .await
            .map_err(|_| "unavailable".to_owned())?;
        drop(guard);
        Ok(())
    }

    /// Local administrator view. `None`: no binding (denies all export).
    pub async fn private_status(
        &self,
        target: &str,
        source: &str,
    ) -> Result<Option<PrivateStatus>> {
        let (target, source) = (target.to_owned(), source.to_owned());
        self.private_blocking(move |h| {
            Ok(h.private_service(&target)?
                .lock()
                .map_err(|_| "unavailable")?
                .private_binding(&source)
                .map(|b| b.status()))
        })
        .await
    }

    /// Trusted-local administrator approval of the EXACT transfer intent for
    /// every hosted role. The signed digest binds both targets, both runtimes,
    /// delegation generations, source, kinds and epochs. Merely presenting a
    /// router signature to `prepare_private_transfer` cannot create this pin.
    /// This is local configuration, not an RPC or a grant/lease installation.
    pub async fn pin_private_transfer(&self, preparation: &Preparation) -> Result<()> {
        preparation
            .verify(&self.inner.config.hub.to_string())
            .map_err(|_| deny())?;
        let roles = self.private_roles(&preparation.terms())?;
        let prep = preparation.clone();
        self.private_blocking(move |h| {
            for (_, coglet) in &roles {
                h.private_service(coglet)?
                    .lock()
                    .map_err(|_| "unavailable")?
                    .private_pin_transfer(&prep)?;
            }
            Ok(())
        })
        .await
    }

    /// Step 2 of the ADR saga. Requires prior trusted-local `pin_private_transfer`
    /// approval of BOTH participants/source. Verifies the preparation against
    /// the pinned router, local target pins and delegation generations; durably
    /// installs a pending deny-all binding (purging the old owner's private
    /// queue/leases and invalidating its source sessions) in each hosted
    /// target's WAL; waits for in-flight publications; and only then returns
    /// this runtime's signed acknowledgment. Identical retry returns the same
    /// ack; different bytes, other pending transfers and stale epochs conflict.
    /// A transport drain timeout leaves the fence in place (retry the same
    /// preparation). With two local roles the WAL writes are sequential, so a
    /// failure between them is repaired by the same identical retry.
    pub async fn prepare_private_transfer(
        &self,
        preparation: &Preparation,
        runtime_key: &iroh::SecretKey,
    ) -> Result<Ack> {
        let hub = self.inner.config.hub.to_string();
        preparation.verify(&hub).map_err(|_| deny())?;
        if runtime_key.public() != self.inner.config.device {
            return Err(deny());
        }
        let terms = preparation.terms();
        let roles = self.private_roles(&terms)?;
        let prep = preparation.clone();
        let work_roles = roles.clone();
        self.private_blocking(move |h| {
            for (role, coglet) in &work_roles {
                let service = h.private_service(coglet)?;
                let mut locked = service.lock().map_err(|_| "unavailable")?;
                locked.private_prepare(*role, &prep)?;
            }
            Ok(())
        })
        .await?;
        let (prep, work_roles) = (preparation.clone(), roles.clone());
        let (retained, complete) = self
            .private_blocking(move |h| {
                let mut retained: Option<Ack> = None;
                let mut complete = true;
                for (_, coglet) in &work_roles {
                    let ack = h
                        .private_service(coglet)?
                        .lock()
                        .map_err(|_| "unavailable")?
                        .private_retained_ack(&prep, &h.inner.config.device.to_string())?;
                    if let Some(ack) = ack {
                        if retained
                            .as_ref()
                            .is_some_and(|old| old.encode() != ack.encode())
                        {
                            return Err(deny());
                        }
                        retained = Some(ack);
                    } else {
                        complete = false;
                    }
                }
                Ok((retained, complete))
            })
            .await?;
        // Exact historical retries return custody only. Never re-fence or wait
        // for a newer owner's publications, and never require a new signature.
        if complete {
            return retained.ok_or_else(deny);
        }
        // The fence is already durable, so new permits are refused. Wait out
        // existing ones before this ack may assert old publication is fenced.
        for (_, coglet) in &roles {
            self.drain_private_fence(coglet).await?;
        }
        let ack = match retained {
            Some(ack) => ack,
            None => Ack::sign(preparation, runtime_key).map_err(|_| deny())?,
        };
        let (prep, retained_ack) = (preparation.clone(), ack.clone());
        self.private_blocking(move |h| {
            for (_, coglet) in &roles {
                h.private_service(coglet)?
                    .lock()
                    .map_err(|_| "unavailable")?
                    .private_acknowledge(
                        &prep,
                        &retained_ack,
                        &h.inner.config.device.to_string(),
                    )?;
            }
            Ok(())
        })
        .await?;
        Ok(ack)
    }

    /// Step 4 of the ADR saga. Only a router-signed certificate matching the
    /// retained durable preparation and listing this runtime's ack digest can
    /// activate the new owner at the new epoch; the old owner becomes a
    /// tombstone. Installs no actor binding, adapter lease or peer grant.
    /// Identical historical retry is lookup-only, even after a later transfer.
    pub async fn commit_private_transfer(&self, commit: &Commit) -> Result<()> {
        let terms = commit.terms();
        let roles = self.private_roles(&terms)?;
        let hub = self.inner.config.hub.to_string();
        let commit = commit.clone();
        self.private_blocking(move |h| {
            for (_, coglet) in &roles {
                h.private_service(coglet)?
                    .lock()
                    .map_err(|_| "unavailable")?
                    .private_commit(&hub, &commit)?;
            }
            Ok(())
        })
        .await
    }

    /// Fresh bounded check + short publication fence for ONE transport poll.
    /// Never waits (uniform refusal when a prepare holds the fence). The WAL
    /// binding, not any process-local flag, is authoritative. Blocking WAL
    /// access on first use: call from a blocking context.
    pub fn authorize_private_export(
        &self,
        target: &str,
        source: &str,
        kind: &str,
        actor: &str,
    ) -> Result<PrivateExportPermit> {
        let fence = self
            .private_fence(target)
            .ok_or_else(deny)?
            .try_read_owned()
            .map_err(|_| deny())?;
        let (epoch, revision) = self
            .private_service(target)?
            .lock()
            .map_err(|_| "unavailable")?
            .private_check(source, kind, actor)?;
        Ok(PrivateExportPermit {
            _fence: fence,
            instance: self.inner.daemon_instance.clone(),
            target: target.to_owned(),
            source: source.to_owned(),
            kind: kind.to_owned(),
            actor: actor.to_owned(),
            epoch,
            revision,
        })
    }

    /// Final check immediately before bytes leave: the same exact binding and
    /// epoch must still be current. Required for any value obtained earlier.
    pub fn recheck_private_export(&self, permit: &PrivateExportPermit) -> Result<()> {
        if permit.instance != self.inner.daemon_instance {
            return Err(deny());
        }
        let binding = self
            .private_service(&permit.target)?
            .lock()
            .map_err(|_| "unavailable")?
            .private_check(&permit.source, &permit.kind, &permit.actor)?;
        if binding == (permit.epoch, permit.revision) {
            Ok(())
        } else {
            Err(deny())
        }
    }
}
