//! Retained-LKG recovery for the trusted, in-process optimizer embedding only.
//! Historical stability is not current permission. Output remains revoked.
#[cfg(test)]
#[path = "restore/freshness_tests.rs"]
mod freshness_tests;
mod signing;

use super::durable_probation::{ProbationSupervisor, SupervisionDecision};
use super::local_emergency::{Revocation, StopReconciliation};
use super::{
    BuiltCandidate, GateBinding, Policy, PromotionAuthority, PromotionBoundary, PromotionCaller,
    admission,
    dispatch::custody,
    dispatch_check::{self, CheckedCommand, Eligibility},
    registration,
};
use crate::{Error, Kernel, Result, audit};
use coglet_proto::{
    manage_patch::Patch,
    transport::{Role, Session},
    wire,
};
use coglet_runtime::{DeviceHandler, InstalledPatchBasis};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS promotion_restore_v1(
        operation TEXT PRIMARY KEY NOT NULL, failed TEXT NOT NULL UNIQUE, target TEXT NOT NULL,
        intent BLOB NOT NULL CHECK(length(intent) BETWEEN 1 AND 1048576),
        base BLOB NOT NULL CHECK(length(base) BETWEEN 2 AND 1048576),
        files BLOB NOT NULL CHECK(length(files) BETWEEN 2 AND 67108864)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS promotion_restore_signed_v1(
        operation TEXT PRIMARY KEY NOT NULL, bundle BLOB NOT NULL CHECK(length(bundle) BETWEEN 1 AND 67108864)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS promotion_restore_completed_v1(
        operation TEXT PRIMARY KEY NOT NULL
    ) WITHOUT ROWID;")?;
    for table in [
        "promotion_restore_v1",
        "promotion_restore_signed_v1",
        "promotion_restore_completed_v1",
    ] {
        db.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS {table}_no_replace BEFORE INSERT ON {table}
            WHEN EXISTS(SELECT 1 FROM {table} WHERE operation=NEW.operation)
            BEGIN SELECT RAISE(ABORT,'retained restore'); END;
            CREATE TRIGGER IF NOT EXISTS {table}_no_update BEFORE UPDATE ON {table}
            BEGIN SELECT RAISE(ABORT,'immutable restore'); END;
            CREATE TRIGGER IF NOT EXISTS {table}_no_delete BEFORE DELETE ON {table}
            BEGIN SELECT RAISE(ABORT,'retained restore'); END;"
        ))?;
    }
    // Immutable named-key custody must also survive REPLACE on the secondary
    // unique failed-operation key when recursive triggers are disabled.
    db.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS promotion_restore_failed_no_replace
        BEFORE INSERT ON promotion_restore_v1
        WHEN EXISTS(SELECT 1 FROM promotion_restore_v1 WHERE failed=NEW.failed)
        BEGIN SELECT RAISE(ABORT,'retained failed restore'); END;",
    )?;
    Ok(())
}

/// A code receipt never means private data/world effects were undone or outputs
/// rearmed. Errors preserve the authentic reserved acknowledgement and original
/// stop reconciliation (including its failure), rather than inventing a stop.
#[derive(Debug)]
pub struct RestoreOutcome {
    pub revocation: Revocation,
    pub stop: std::result::Result<StopReconciliation, super::local_emergency::EmergencyError>,
    pub restore: Result<Value>,
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Denied) }
}

fn current_policy(tx: &Transaction<'_>, target: &str) -> Result<(Policy, Vec<u8>, String)> {
    let (role, repo, bytes): (String, String, Vec<u8>) = tx.query_row(
        "SELECT r.role,r.repo,p.document FROM policy_registry r JOIN policy_current c ON c.target=r.target
         JOIN policy_revisions p ON p.target=c.target AND p.revision=c.revision
         WHERE r.target=?1 AND length(p.document)<=65536", [target],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    Ok((
        Policy::parse(&wire::decode(&bytes).map_err(|_| Error::Invalid)?, &role)?,
        bytes,
        repo,
    ))
}

fn authorize(
    e: &Eligibility<'_>,
    tx: &Transaction<'_>,
    caller: &PromotionCaller,
    receipt: bool,
) -> Result<String> {
    let r = registration::load(tx, e.target)?;
    let now = (e.clock)().ok_or(Error::Denied)?;
    require(r.device == e.device.to_string())?;
    registration::check(tx, e.hub, &r, now)?;
    if receipt {
        registration::check_receipt(tx, &r, now)?;
    }
    if let Some(ticket) = &caller.ticket {
        let ended: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",
            params![caller.actor, ticket.ticket_id],
            |r| r.get(0),
        )?;
        require(!ended)?;
    }
    let revision = e.authority.authorize(caller, e.target, "rollback")?;
    require(!revision.is_empty())?;
    // A bounded local callback can still cross grant/delegation expiry. Never
    // let its earlier clock sample authorize the subsequent transport poll.
    let after = (e.clock)()
        .filter(|after| *after >= now)
        .ok_or(Error::Denied)?;
    registration::check(tx, e.hub, &r, after)?;
    if receipt {
        registration::check_receipt(tx, &r, after)?;
    }
    Ok(revision)
}

pub(super) fn exists(tx: &Transaction<'_>, operation: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM promotion_restore_v1 WHERE operation=?1)",
        [operation],
        |r| r.get(0),
    )?)
}

fn load(tx: &Transaction<'_>, op: &str) -> Result<(Value, Vec<u8>, BTreeMap<String, String>)> {
    let (intent, base, files): (Vec<u8>, Vec<u8>, Vec<u8>) = tx.query_row(
        "SELECT intent,base,files FROM promotion_restore_v1 WHERE operation=?1",
        [op],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok((
        serde_json::from_slice(&intent)?,
        base,
        serde_json::from_slice(&files)?,
    ))
}

/// Reauthorize an already burned restore immediately after unlocked receiver
/// I/O and before calling its signer. No receiver calls or new reservation here.
fn recheck_unsigned_signing(
    e: &Eligibility<'_>,
    tx: &Transaction<'_>,
    expected: &GateBinding,
) -> Result<()> {
    let (i, _, files) = load(tx, e.operation)?;
    let caller: PromotionCaller = serde_json::from_value(i["caller"].clone())?;
    with_current_authorization(e, tx, &caller, |checked, revision| {
        recheck_unsigned_signing_at(checked, tx, expected, &i, &files, revision)
    })
}

/// Fence the complete pre-signer callback sequence, not only the first check.
fn with_current_authorization<T>(
    e: &Eligibility<'_>,
    tx: &Transaction<'_>,
    caller: &PromotionCaller,
    work: impl FnOnce(&Eligibility<'_>, &str) -> Result<T>,
) -> Result<T> {
    // Carry every observed clock sample across the entire callback sequence,
    // not merely across each individual authorize() call. Refusal is sticky for
    // this recheck; a later recovered sample cannot rescue a regression.
    let high_water = std::cell::Cell::new(None::<u64>);
    let fault = std::cell::Cell::new(false);
    let clock = || {
        if fault.get() {
            return None;
        }
        match (e.clock)() {
            Some(now) if high_water.get().is_none_or(|old| now >= old) => {
                high_water.set(Some(now));
                Some(now)
            }
            _ => {
                fault.set(true);
                None
            }
        }
    };
    let checked = Eligibility {
        target: e.target,
        operation: e.operation,
        device: e.device,
        authority: e.authority,
        hub: e.hub,
        clock: &clock,
    };
    let revision = authorize(&checked, tx, caller, false)?;
    let result = work(&checked, &revision)?;
    // Build/compatibility/executable callbacks can revoke rollback permission
    // or cross registration expiry. Post-sign retention refusal is too late.
    require(authorize(&checked, tx, caller, false)? == revision)?;
    Ok(result)
}

fn recheck_unsigned_signing_at(
    e: &Eligibility<'_>,
    tx: &Transaction<'_>,
    expected: &GateBinding,
    i: &Value,
    files: &BTreeMap<String, String>,
    revision: &str,
) -> Result<()> {
    let r = registration::load(tx, e.target)?;
    let (policy, _, repo) = current_policy(tx, e.target)?;
    let b = binding(i)?;
    require(
        i["authorization"] == revision
            && i["target"] == e.target
            && i["device"] == e.device.to_string()
            && i["router"] == e.hub.to_string()
            && i["grant_generation"].as_u64() == Some(r.grant_generation)
            && i["delegation_generation"] == r.delegation["statement"]["generation"]
            && i["policy"] == policy.revision()
            && i["repo"] == repo
            && b.coglet == expected.coglet
            && b.repo == expected.repo
            && b.candidate == expected.candidate
            && b.base == expected.base
            && b.policy_revision == expected.policy_revision
            && b.wasm_sha256 == expected.wasm_sha256,
    )?;
    let current: (String, String) = tx.query_row(
        "SELECT generation,state FROM promotion_state WHERE target=?1",
        [e.target],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    require(
        current.1 == "rollback_required"
            && (i["failed_generation"] == current.0 || i["generation"] == current.0),
    )?;
    let built = e.authority.built_candidate(&b)?;
    require(i["signature_ref"] == built.signature_ref && built.wasm_sha256 == b.wasm_sha256)?;
    e.authority.compatibility(&b, &built)?;
    e.authority.executable_policy(&b, &built, files)?;
    super::installed_basis::stable_provenance(
        tx,
        &e.device.to_string(),
        &i["stable_applied"],
        files,
    )?;
    custody::require_signing_claim(tx, e.operation)
}

/// Restore-specific eligibility: no proposed/stable-current requirement and no
/// fabricated promotion receipt. Retained stable code and fresh rollback scope
/// are checked independently at signing, dispatch, and EVERY transport poll.
pub(super) fn check(
    e: &Eligibility<'_>,
    tx: &Transaction<'_>,
    receipt: bool,
) -> Result<CheckedCommand> {
    let (i, base, files) = load(tx, e.operation)?;
    require(
        i["target"] == e.target
            && i["device"] == e.device.to_string()
            && i["router"] == e.hub.to_string(),
    )?;
    let caller: PromotionCaller = serde_json::from_value(i["caller"].clone())?;
    let revision = authorize(e, tx, &caller, receipt)?;
    let registration = registration::load(tx, e.target)?;
    require(
        i["authorization"] == revision
            && i["grant_generation"].as_u64() == Some(registration.grant_generation)
            && i["delegation_generation"] == registration.delegation["statement"]["generation"],
    )?;
    let (policy, document, repo) = current_policy(tx, e.target)?;
    if !receipt {
        require(i["policy"] == policy.revision() && i["repo"] == repo)?;
    }
    let state: (String, String) = tx.query_row(
        "SELECT generation,state FROM promotion_state WHERE target=?1",
        [e.target],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !receipt {
        require(
            state.1 == "rollback_required"
                && (i["failed_generation"] == state.0 || i["generation"] == state.0),
        )?;
    }
    let binding = binding(&i)?;
    if !receipt {
        let built = e.authority.built_candidate(&binding)?;
        require(
            built.wasm_sha256 == binding.wasm_sha256 && i["signature_ref"] == built.signature_ref,
        )?;
        e.authority.compatibility(&binding, &built)?;
        e.authority.executable_policy(&binding, &built, &files)?;
    }
    // Immutable stable provenance is rechecked; the pointer must still name the
    // selected stable snapshot, not a caller-selected rollback destination.
    super::installed_basis::stable_provenance_at(
        tx,
        &e.device.to_string(),
        &i["stable_applied"],
        &files,
        !receipt,
    )?;
    let bundle: Vec<u8> = tx.query_row(
        "SELECT bundle FROM promotion_restore_signed_v1 WHERE operation=?1",
        [e.operation],
        |r| r.get(0),
    )?;
    let patch = Patch::decode(&bundle).map_err(|_| Error::Invalid)?;
    let generation = number(&i, "generation")?;
    custody::require_signing_claim(tx, e.operation)?;
    let watermark: String = tx.query_row(
        "SELECT generation FROM promotion_signing_watermarks WHERE target=?1",
        [e.target],
        |r| r.get(0),
    )?;
    require(
        generation > number(&i, "floor")?
            && watermark.parse::<u64>().map_err(|_| Error::Invalid)? >= generation,
    )?;
    require(
        patch.value()["generation"].as_u64() == Some(generation)
            && patch.value()["revision"] == binding.candidate,
    )?;
    let candidate = dispatch_check::prepare_code(
        &patch,
        &e.hub.to_string(),
        e.target,
        &base,
        binding.base.as_deref(),
        number(&i, "floor")?,
        &binding.wasm_sha256,
    )?;
    require(candidate.files() == &files)?;
    require(authorize(e, tx, &caller, receipt)? == revision)?;
    let mut context = json!({"actor":caller.actor});
    if let Some(ticket) = caller.ticket {
        context["ticket"] = json!(ticket.ticket_id);
    }
    let command = CheckedCommand {
        context,
        sha256: hex::encode(Sha256::digest(&bundle)),
        bundle,
        policy,
        policy_document: document,
    };
    match custody::attempt(tx, e.operation)? {
        Some(attempt) => attempt.matches(
            &super::dispatch::patch_request(e.target, e.operation, &command),
            &command.sha256,
        )?,
        None if receipt => return Err(Error::Denied),
        None => {}
    }
    Ok(command)
}
fn number(i: &Value, key: &str) -> Result<u64> {
    i[key]
        .as_str()
        .ok_or(Error::Invalid)?
        .parse()
        .map_err(|_| Error::Invalid)
}
pub(super) fn dispatch_binding(tx: &Transaction<'_>, operation: &str) -> Result<GateBinding> {
    binding(&load(tx, operation)?.0)
}

pub(super) fn binding(i: &Value) -> Result<GateBinding> {
    let text = |key: &str| -> Result<String> { Ok(i[key].as_str().ok_or(Error::Invalid)?.into()) };
    Ok(GateBinding {
        coglet: text("target")?,
        repo: text("repo")?,
        candidate: text("candidate")?,
        base: Some(text("base_tree")?),
        policy_revision: text("policy")?,
        wasm_sha256: text("wasm")?,
    })
}

/// Exact sole-Store inputs for an operator-pinned restore signer. This is code
/// custody, not authority to sign, transmit, undo private state, or enable output.
#[derive(Debug)]
pub struct RestoreSigningSnapshot {
    pub operation_id: String,
    pub generation: u64,
    pub base_files: BTreeMap<String, String>,
    pub files: BTreeMap<String, String>,
}

impl crate::Store {
    /// Resolve by the kernel-selected target/generation passed to prepare().
    /// Only a committed, one-shot signing claim can expose the retained inputs.
    pub fn restore_signing_snapshot(
        &mut self,
        target: &str,
        generation: u64,
    ) -> Result<RestoreSigningSnapshot> {
        let tx = self.db.transaction()?;
        let mut q =
            tx.prepare("SELECT operation,intent FROM promotion_restore_v1 WHERE target=?1")?;
        let rows = q.query_map([target], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (operation, bytes) = row?;
            let i: Value = serde_json::from_slice(&bytes)?;
            if number(&i, "generation")? != generation {
                continue;
            }
            custody::require_signing_claim(&tx, &operation)?;
            let (_, base, files) = load(&tx, &operation)?;
            return Ok(RestoreSigningSnapshot {
                operation_id: operation,
                generation,
                base_files: serde_json::from_slice(&base)?,
                files,
            });
        }
        Err(Error::Denied)
    }
}

impl Kernel {
    /// Optimizer-owned trusted-local composition. The DeviceHandler is the real
    /// producer, not caller JSON. Call after either begin/check returns rollback.
    /// The API never accepts a rollback commit or a generation from its caller.
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_retained_lkg(
        &self,
        supervisor: &ProbationSupervisor,
        device: &DeviceHandler,
        caller: PromotionCaller,
        session: Session,
        authority: Arc<dyn PromotionAuthority>,
        signer: Arc<dyn PromotionBoundary>,
    ) -> Result<RestoreOutcome> {
        let emergency = &supervisor.emergency;
        let revocation = emergency.revoke().await.map_err(|_| Error::Unavailable)?;
        let stop = emergency.reconcile_stop().await;
        let restore = if revocation.in_flight_drained() {
            self.restore_inner(supervisor, device, caller, session, authority, signer)
                .await
        } else {
            Err(Error::Unavailable)
        };
        Ok(RestoreOutcome {
            revocation,
            stop,
            restore,
        })
    }

    /// Automatic check + restore; existing observe-only callers retain their
    /// existing behavior. Scheduling and local adapter provisioning stay explicit.
    #[allow(clippy::too_many_arguments)]
    pub async fn check_promotion_probation_and_restore(
        &self,
        supervisor: &ProbationSupervisor,
        device: &DeviceHandler,
        caller: PromotionCaller,
        session: Session,
        authority: Arc<dyn PromotionAuthority>,
        signer: Arc<dyn PromotionBoundary>,
    ) -> Result<std::result::Result<SupervisionDecision, RestoreOutcome>> {
        match self.check_promotion_probation(supervisor).await {
            Ok(decision @ (SupervisionDecision::Observing | SupervisionDecision::Stable)) => {
                Ok(Ok(decision))
            }
            // Failed durable supervision may retain a poisoned guard. Obtain a
            // fresh authentic fence/stop result; restore eligibility will refuse
            // that guard, rather than losing containment evidence to an error.
            Ok(SupervisionDecision::RollbackRequired(_)) | Err(_) => Ok(Err(self
                .restore_retained_lkg(supervisor, device, caller, session, authority, signer)
                .await?)),
        }
    }

    async fn reconcile_restore_originals(
        &self,
        target: &str,
        caller: &PromotionCaller,
        session: &Session,
        authority: Arc<dyn PromotionAuthority>,
    ) -> Result<()> {
        // The receipt-only driver shares bounded dispatch admission. Synchronous
        // Store/Authority work must never run on the async reactor. The worker
        // owns its permit until the actual I/O future has been destroyed.
        let permit = self
            .dispatch
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let (cancel, cancelled) = tokio::sync::watch::channel(false);
        struct Cancel(tokio::sync::watch::Sender<bool>);
        impl Drop for Cancel {
            fn drop(&mut self) {
                self.0.send_replace(true);
            }
        }
        let _cancel = Cancel(cancel);
        let (kernel, target, caller, session) = (
            self.clone(),
            target.to_owned(),
            caller.clone(),
            session.clone(),
        );
        let runtime = tokio::runtime::Handle::current();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let child = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            runtime.block_on(kernel.reconcile_restore_originals_driver(
                &target,
                &caller,
                &session,
                authority.as_ref(),
                cancelled,
                deadline,
            ))
        });
        tokio::time::timeout_at(deadline, child)
            .await
            .map_err(|_| Error::DeadlineExceeded)?
            .map_err(|_| Error::Unavailable)?
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_restore_originals_driver(
        &self,
        target: &str,
        caller: &PromotionCaller,
        session: &Session,
        authority: &dyn PromotionAuthority,
        cancelled: tokio::sync::watch::Receiver<bool>,
        deadline: tokio::time::Instant,
    ) -> Result<()> {
        use std::{
            future::{Future, poll_fn},
            task::Poll,
            time::Duration,
        };
        let t = target.to_owned();
        let attempts = self.work(move |s| {
            let mut q = s.store.db.prepare("SELECT a.operation_id FROM promotion_dispatch_attempts a
                JOIN promotion_outbox o ON o.operation_id=a.operation_id WHERE o.target=?1
                AND NOT EXISTS(SELECT 1 FROM promotion_dispatch_receipts r WHERE r.operation_id=a.operation_id AND r.terminal=1)")?;
            Ok(q.query_map([t], |r|r.get::<_,String>(0))?.collect::<std::result::Result<Vec<_>,_>>()?)
        }).await?;
        for operation in attempts {
            let patch = {
                let mut s = self.state.lock().map_err(|_| Error::Unavailable)?;
                let tx = s.store.db.transaction()?;
                custody::attempt(&tx, &operation)?
                    .ok_or(Error::Denied)?
                    .request()?
            };
            require(
                patch["target"] == target
                    && patch["context"]["actor"] == caller.actor
                    && patch["context"].get("ticket").and_then(Value::as_str)
                        == caller.ticket.as_ref().map(|t| t.ticket_id.as_str()),
            )?;
            let request = json!({"method":"hub.receipt","target":target,"correlation_id":admission::id(),
                "timeout_ms":5000,"context":patch["context"],"params":{"operation_id":operation}});
            let mut sending = Box::pin(session.request(request.clone()));
            let mut changed = self.changed.subscribe();
            let reply = loop {
                let guarded = poll_fn(|cx| {
                    let result = (|| {
                        let mut s = self.state.lock().map_err(|_| Error::Denied)?;
                        let fence = self.boundary.lock().map_err(|_| Error::Denied)?;
                        require(
                            s.hub == session.local() && !fence.revoked.contains(&session.peer()),
                        )?;
                        let hub = s.hub;
                        let clock = s.clock.clone();
                        let e = Eligibility {
                            target,
                            operation: &operation,
                            device: session.peer(),
                            authority,
                            hub,
                            clock: clock.as_ref(),
                        };
                        super::dispatch::fence::poll_transport(
                            &mut s.store.db,
                            |tx| {
                                require(
                                    !*cancelled.borrow() && tokio::time::Instant::now() < deadline,
                                )?;
                                authorize(&e, tx, caller, true)?;
                                Ok(None)
                            },
                            || sending.as_mut().poll(cx),
                            |tx, reply| {
                                let reply = reply.map_err(|_| Error::Unavailable)?;
                                require(
                                    reply["correlation_id"] == request["correlation_id"]
                                        && !*cancelled.borrow()
                                        && tokio::time::Instant::now() < deadline,
                                )?;
                                authorize(&e, tx, caller, true)?;
                                custody::record(tx, &patch, &reply)
                            },
                        )
                    })();
                    result
                        .map(|p| p.map(Ok))
                        .unwrap_or_else(|e| Poll::Ready(Err(e)))
                });
                tokio::select! {
                    result = guarded => break result?,
                    _ = tokio::time::sleep_until(deadline) => return Err(Error::DeadlineExceeded),
                    _ = changed.changed() => continue,
                    _ = tokio::time::sleep(Duration::from_millis(25)) => continue,
                }
            };
            require(matches!(
                reply["result"]["state"].as_str(),
                Some("applied" | "failed")
            ))?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn restore_inner(
        &self,
        supervisor: &ProbationSupervisor,
        device: &DeviceHandler,
        caller: PromotionCaller,
        session: Session,
        authority: Arc<dyn PromotionAuthority>,
        signer: Arc<dyn PromotionBoundary>,
    ) -> Result<Value> {
        require(session.role() == Role::Hub && session.selected_version().is_some())?;
        let target = supervisor.emergency.binding().target.clone();
        require(
            caller.actor == supervisor.emergency.binding().actor
                && caller.ticket.as_ref().map(|t| t.ticket_id.as_str())
                    == supervisor.emergency.binding().ticket.as_deref(),
        )?;
        let failed = supervisor.operation.clone();
        let f = failed.clone();
        let prior = self
            .work(move |s| {
                Ok(s.store
                    .db
                    .query_row(
                        "SELECT operation FROM promotion_restore_v1 WHERE failed=?1",
                        [f],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?)
            })
            .await?;
        let op = if let Some(prior) = prior {
            // A committed claim without exact signed custody is an abandoned
            // one-shot attempt. Never call prepare again or invent dispatch.
            let retained = prior.clone();
            let signed = self
                .work(move |s| {
                    Ok(s.store.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM promotion_restore_signed_v1 WHERE operation=?1)",
                [retained], |r| r.get::<_, bool>(0),
            )?)
                })
                .await?;
            require(signed)?;
            prior
        } else {
            self.reconcile_restore_originals(&target, &caller, &session, authority.clone())
                .await?;
            // Observe only after original-operation reconciliation. Both producer
            // and Store refuse any remaining queue/unknown effect.
            let scope = coglet_proto::authority::Scope {
                actor: caller.actor.clone(),
                ticket: caller.ticket.as_ref().map(|t| t.ticket_id.clone()),
            };
            let basis = device
                .installed_patch_basis(&target, &scope)
                .await
                .map_err(|_| Error::Unavailable)?;
            let (t, f, c, a) = (
                target.clone(),
                failed.clone(),
                caller.clone(),
                authority.clone(),
            );
            let boundary = self.boundary.clone();
            let peer = session.peer();
            // Share dispatch capacity before burning a one-shot generation.
            let permit = self
                .dispatch
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Full)?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            let reserved = self
                .work(move |s| {
                    let fence = boundary.lock().map_err(|_| Error::Denied)?;
                    require(!fence.revoked.contains(&peer))?;
                    let tx = s
                        .store
                        .db
                        .transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let e = Eligibility {
                        target: &t,
                        operation: &f,
                        device: peer,
                        authority: a.as_ref(),
                        hub: s.hub,
                        clock: s.clock.as_ref(),
                    };
                    let op = reserve(&tx, &e, &f, &c, &basis)?;
                    tx.commit()?;
                    Ok(op)
                })
                .await?;
            // One-shot signing is outside all Store/Authority locks and off the
            // reactor. An abandoned worker retains capacity until its real exit.
            let (operation, binding, generation) = reserved;
            let (o, t, a) = (operation.clone(), target.clone(), authority.clone());
            let boundary = self.boundary.clone();
            let kernel = self.clone();
            let restore_signer = signer.clone();
            let local = session.local();
            let runtime = tokio::runtime::Handle::current();
            signing::run(permit, deadline, move |guard| {
                guard.ready()?;
                let admission = a.installed_manifest(&binding)?;
                runtime.block_on(async {
                    tokio::time::timeout_at(deadline, admission.check_current_for_new_effect())
                        .await.map_err(|_| Error::DeadlineExceeded)?
                        .map_err(|_| Error::Denied)
                })?;
                guard.ready()?;
                a.now_ms()?;
                {
                    let mut s = kernel.state.lock().map_err(|_| Error::Denied)?;
                    let fence = boundary.lock().map_err(|_| Error::Denied)?;
                    guard.ready()?;
                    require(s.hub == local && !fence.revoked.contains(&peer))?;
                    let hub = s.hub;
                    let clock = s.clock.clone();
                    let tx = s.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let e = Eligibility {target:&t,operation:&o,device:peer,authority:a.as_ref(),hub,clock:clock.as_ref()};
                    recheck_unsigned_signing(&e, &tx, &binding)?;
                    guard.ready()?;
                }
                let signed = restore_signer.prepare(&binding, generation)?;
                guard.ready()?;
                let mut s = kernel.state.lock().map_err(|_| Error::Denied)?;
                let fence = boundary.lock().map_err(|_|Error::Denied)?;
                guard.ready()?;
                require(s.hub == local && !fence.revoked.contains(&peer))?;
                let hub = s.hub;
                let clock = s.clock.clone();
                let tx = s.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                require(signed.sha256 == hex::encode(Sha256::digest(&signed.patch)))?;
                let (_,base,_) = load(&tx,&o)?;
                require(dispatch_check::encode_base(&signed.base_files)? == base)?;
                written(tx.execute("INSERT INTO promotion_restore_signed_v1 VALUES(?1,?2)",params![o,signed.patch])?)?;
                let e = Eligibility {target:&t,operation:&o,device:peer,authority:a.as_ref(),hub,clock:clock.as_ref()};
                check(&e,&tx,false)?;
                audit(&tx,json!({"method":"operator.restore_signed","operation_id":o,"outcome":"retained"}))?;
                guard.ready()?;
                tx.commit()?;
                Ok(())
            }).await?;
            operation
        };
        let reply = self
            .dispatch_promotion(&target, &op, session, authority, signer)
            .await?;
        if reply["result"]["state"] == "applied" {
            let (o, t) = (op.clone(), target.clone());
            self.work(move |s| {
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                complete(&tx, &t, &o)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        }
        Ok(reply)
    }
}

fn written(count: usize) -> Result<()> {
    if count != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}

/// A retained late receipt can be historical without moving newer lifecycle.
/// Completion, its marker and audit share the exact caller-owned transaction.
pub(super) fn complete(tx: &Transaction<'_>, target: &str, operation: &str) -> Result<()> {
    let (i, _, _) = load(tx, operation)?;
    require(i["target"] == target)?;
    require(custody::terminal(tx, operation)?.is_some_and(|r| r["result"]["state"] == "applied"))?;
    let completed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM promotion_restore_completed_v1 WHERE operation=?1)",
        [operation],
        |r| r.get(0),
    )?;
    if completed {
        return Ok(());
    }
    let current: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM promotion_state WHERE target=?1 AND state='rollback_required' AND generation=?2)",
        params![target, i["failed_generation"].as_str()], |r| r.get(0),
    )?;
    if !current {
        // Receipt custody is retained, but no claim of changing this lifecycle.
        return Ok(());
    }
    written(tx.execute(
        "UPDATE promotion_state SET generation=?2,live_commit=?3,proposal=NULL WHERE target=?1 AND state='rollback_required' AND generation=?4",
        params![target, i["generation"].as_str(), i["candidate"].as_str(), i["failed_generation"].as_str()],
    )?)?;
    written(tx.execute(
        "INSERT INTO promotion_restore_completed_v1 VALUES(?1)",
        [operation],
    )?)?;
    audit(
        tx,
        json!({"method":"operator.restore_complete","operation_id":operation,"outcome":"code_applied_outputs_fenced"}),
    )
}

fn reserve(
    tx: &Transaction<'_>,
    e: &Eligibility<'_>,
    failed: &str,
    caller: &PromotionCaller,
    basis: &InstalledPatchBasis,
) -> Result<(String, GateBinding, u64)> {
    let revision = authorize(e, tx, caller, false)?;
    require(basis.applied()["code"]["operation_id"] == failed)?;
    let terminal = custody::terminal(tx, failed)?.ok_or(Error::Denied)?;
    require(
        terminal["result"]["state"] == "applied"
            && terminal["result"] == basis.applied()["receipt"],
    )?;
    let r = registration::load(tx, e.target)?;
    require(
        basis.router() == e.hub.to_string()
            && basis.device() == e.device.to_string()
            && basis.target() == e.target
            && basis.reader().actor == caller.actor
            && basis.reader().ticket.as_deref()
                == caller.ticket.as_ref().map(|t| t.ticket_id.as_str())
            && basis.grant_generation() == r.grant_generation
            && Some(basis.delegation_generation())
                == r.delegation["statement"]["generation"].as_u64(),
    )?;
    let unresolved: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM promotion_dispatch_attempts a
        JOIN promotion_outbox o ON o.operation_id=a.operation_id WHERE o.target=?1
        AND NOT EXISTS(SELECT 1 FROM promotion_dispatch_receipts r WHERE r.operation_id=a.operation_id AND r.terminal=1))", [e.target], |r|r.get(0))?;
    require(!unresolved)?;
    let failed_generation: String = tx.query_row("SELECT s.generation FROM promotion_state s
        JOIN promotion_outbox o ON o.target=s.target AND o.proposal=s.proposal AND o.generation=s.generation AND o.operation_id=?2
        JOIN promotion_probation_history h ON h.operation=o.operation_id AND h.decision='rollback_required'
        JOIN promotion_probation_checks k ON k.operation=h.operation AND k.pending IS NULL AND k.poisoned=0
        WHERE s.target=?1 AND s.state='rollback_required'", params![e.target,failed], |r|r.get(0)).optional()?.ok_or(Error::Denied)?;
    require(number(&json!({"g":failed_generation}), "g")? == basis.applied_generation())?;
    let (files, applied): (Vec<u8>,Vec<u8>) = tx.query_row("SELECT s.files,p.applied FROM promotion_lkg_current c
        JOIN promotion_lkg_snapshots s USING(target,generation) JOIN promotion_probation_pins p ON p.operation=s.operation
        WHERE s.target=?1", [e.target], |r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(Error::Denied)?;
    let files_map: BTreeMap<String, String> = serde_json::from_slice(&files)?;
    let applied: Value = serde_json::from_slice(&applied)?;
    super::installed_basis::stable_provenance(
        tx,
        &e.device.to_string(),
        &applied["result"],
        &files_map,
    )?;
    let (policy, _, repo) = current_policy(tx, e.target)?;
    let candidate = applied["result"]["commit"].as_str().ok_or(Error::Denied)?;
    let wasm = applied["result"]["executable_sha256"]
        .as_str()
        .ok_or(Error::Denied)?;
    let binding = GateBinding {
        coglet: e.target.into(),
        repo: repo.clone(),
        candidate: candidate.into(),
        base: Some(basis.tree().into()),
        policy_revision: policy.revision().into(),
        wasm_sha256: wasm.into(),
    };
    let built: BuiltCandidate = e.authority.built_candidate(&binding)?;
    require(built.wasm_sha256 == wasm)?;
    e.authority.compatibility(&binding, &built)?;
    e.authority
        .executable_policy(&binding, &built, &files_map)?;
    let admission = e.authority.installed_manifest(&binding)?;
    require(
        admission.tree() == binding.candidate && admission.matches_observation(basis, &files_map),
    )?;
    let generation = super::reservation::burn(tx, e.target, basis.generation_floor())?;
    let operation = admission::id();
    let i = json!({"target":e.target,"device":e.device.to_string(),"router":e.hub.to_string(),"caller":caller,
        "failed_generation":failed_generation,"generation":generation.to_string(),"floor":basis.generation_floor().to_string(),
        "policy":policy.revision(),"repo":repo,"candidate":candidate,"base_tree":basis.tree(),"wasm":wasm,
        "signature_ref":built.signature_ref,"stable_applied":applied["result"],
        "authorization":revision,"grant_generation":r.grant_generation,
        "delegation_generation":basis.delegation_generation()});
    let intent = serde_json::to_vec(&i)?;
    require(intent.len() <= 1048576)?;
    written(tx.execute(
        "INSERT INTO promotion_restore_v1 VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            operation,
            failed,
            e.target,
            intent,
            dispatch_check::encode_base(basis.files())?,
            files
        ],
    )?)?;
    custody::claim_signing(tx, e.target, &operation, generation)?;
    require(authorize(e, tx, caller, false)? == revision)?;
    audit(
        tx,
        json!({"method":"operator.restore_reserve","operation_id":operation,"generation":generation,"outcome":"burned"}),
    )?;
    Ok((operation, binding, generation))
}
