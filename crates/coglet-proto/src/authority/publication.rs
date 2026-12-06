//! Conservative, trusted-local publication/drain interlock in the sole Authority DB.
//!
//! This is NOT remote revocation authority or a receiver admission proof. A local
//! reset cannot retract already delivered bytes. Installed private paths remain
//! disabled until their actual provider/receiver checks adopt a qualified fence.
//!
//! One pending drain denies ALL registrations in this database. Authority-changing
//! SQL refuses while ANY registration is live, including calls through `_in` and
//! independent connections. A mutation owner first persists a drain, releases its
//! locks, waits for transport retirement, then atomically completes its operation
//! and the drain. No successful mutation/receipt may precede that retirement.
//! Crash, timeout, missing owner and retirement-write failure never imply drain.
use super::*;
use crate::transport::{PublicationRefused, ReplyPublication};
use rusqlite::Transaction;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(test)]
mod tests;

/// Permanent local invocation custody is finite; exhaustion never evicts identities.
pub const MAX_RETAINED_PUBLICATIONS: i64 = 4096;

pub(super) fn initialize(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    Authority::initialize_publication_custody_in(&tx)?;
    // Authority's own tables are initialized before this entry point. A bare
    // consumer Store can initialize registry custody without creating authority.
    for table in [
        "proto_peers",
        "proto_grants",
        "proto_scopes",
        "proto_ended_tickets",
        "proto_delegations",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            tx.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_publication_{event}
                 BEFORE {event} ON {table}
                 WHEN EXISTS(SELECT 1 FROM proto_publications WHERE active=1)
                 BEGIN SELECT RAISE(ABORT,'live publication requires drain'); END;"
            ))?;
        }
    }
    tx.commit()?;
    Ok(())
}

impl Authority {
    /// Initialize ONLY publication/drain custody in a consumer's existing schema
    /// writer. Does not create peers/grants, authenticate an owner, register I/O,
    /// retire an obligation or complete a drain. Safe in either Store-open order.
    pub fn initialize_publication_custody_in(tx: &Transaction<'_>) -> Result<()> {
        tx.execute_batch(
            "
        CREATE TABLE IF NOT EXISTS proto_publications(
            id TEXT PRIMARY KEY, owner TEXT NOT NULL, custody TEXT NOT NULL,
            active INTEGER NOT NULL CHECK(active IN (0,1))
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS proto_publications_active ON proto_publications(active);
        CREATE TABLE IF NOT EXISTS proto_publication_drains(
            operation TEXT PRIMARY KEY, digest TEXT NOT NULL,
            completed INTEGER NOT NULL CHECK(completed IN (0,1))
        ) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS proto_publication_identity_immutable
            BEFORE UPDATE ON proto_publications
            WHEN NEW.id != OLD.id OR NEW.owner != OLD.owner OR NEW.custody != OLD.custody
                OR OLD.active != 1 OR NEW.active != 0
            BEGIN SELECT RAISE(ABORT,'immutable publication custody'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_no_delete
            BEFORE DELETE ON proto_publications
            BEGIN SELECT RAISE(ABORT,'retained publication custody'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_no_replace
            BEFORE INSERT ON proto_publications WHEN EXISTS(
                SELECT 1 FROM proto_publications WHERE id=NEW.id)
            BEGIN SELECT RAISE(ABORT,'retained publication identity'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_registration_gate
            BEFORE INSERT ON proto_publications
            WHEN NEW.active != 1 OR EXISTS(
                SELECT 1 FROM proto_publication_drains WHERE completed=0)
            BEGIN SELECT RAISE(ABORT,'publication drain pending'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_drain_immutable
            BEFORE UPDATE ON proto_publication_drains
            WHEN NEW.operation != OLD.operation OR NEW.digest != OLD.digest
                OR OLD.completed != 0 OR NEW.completed != 1
                OR EXISTS(SELECT 1 FROM proto_publications WHERE active=1)
            BEGIN SELECT RAISE(ABORT,'publication drain incomplete'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_drain_no_delete
            BEFORE DELETE ON proto_publication_drains
            BEGIN SELECT RAISE(ABORT,'retained publication drain'); END;
        CREATE TRIGGER IF NOT EXISTS proto_publication_drain_no_replace
            BEFORE INSERT ON proto_publication_drains WHEN EXISTS(
                SELECT 1 FROM proto_publication_drains WHERE operation=NEW.operation)
            BEGIN SELECT RAISE(ABORT,'retained publication drain identity'); END;
    ",
        )?;
        Ok(())
    }
}

/// Original retained operation and digest of its exact inputs. These are local
/// custody keys, not a wire capability. Reusing the ID for other bytes is denied.
#[derive(Clone, Debug)]
pub struct PublicationDrain {
    operation: String,
    digest: String,
}
impl PublicationDrain {
    pub fn new(operation: &str, input_sha256: &str) -> Result<Self> {
        if !valid("correlation-id", &serde_json::json!(operation)) || !hex32(input_sha256) {
            return Err(AuthorityError::InvalidArgument);
        }
        Ok(Self {
            operation: operation.into(),
            digest: input_sha256.into(),
        })
    }
}
fn hex32(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn writer(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("UPDATE proto_peers SET peer=peer WHERE 0", [])?;
    Ok(())
}
fn no_pending(db: &Connection) -> Result<()> {
    let pending: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_publication_drains WHERE completed=0)",
        [],
        |r| r.get(0),
    )?;
    if pending {
        Err(AuthorityError::PermissionDenied)
    } else {
        Ok(())
    }
}
fn exact_drain(db: &Connection, drain: &PublicationDrain) -> Result<bool> {
    let row: Option<(String, bool)> = db
        .query_row(
            "SELECT digest,completed FROM proto_publication_drains WHERE operation=?1",
            [&drain.operation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((digest, completed)) if digest == drain.digest => Ok(completed),
        _ => Err(AuthorityError::PermissionDenied),
    }
}

impl Authority {
    /// Stage denial durably, including in an original-operation admission
    /// transaction. Must COMMIT and release all locks before awaiting retirement.
    /// No authority mutation, receipt success or automatic unfencing is implied.
    pub fn begin_publication_drain_in(
        tx: &Transaction<'_>,
        drain: &PublicationDrain,
    ) -> Result<()> {
        writer(tx)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_publication_drains WHERE operation=?1)",
            [&drain.operation],
            |r| r.get(0),
        )?;
        if exists {
            exact_drain(tx, drain)?;
        } else {
            tx.execute(
                "INSERT INTO proto_publication_drains VALUES(?1,?2,0)",
                params![drain.operation, drain.digest],
            )?;
        }
        Ok(())
    }

    /// Trusted-local standalone staging. This is not synchronous revoke success.
    pub fn begin_publication_drain(&self, drain: &PublicationDrain) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::begin_publication_drain_in(&tx, drain)?;
        tx.commit()?;
        Ok(())
    }

    /// Observation only: it never consumes custody or completes a drain. The
    /// caller owns its original absolute deadline; timeout must leave denial on.
    pub fn publication_drain_ready(&self, drain: &PublicationDrain) -> Result<bool> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state.db.transaction()?;
        exact_drain(&tx, drain)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_publications WHERE active=1)",
            [],
            |r| r.get(0),
        )?;
        Ok(!active)
    }

    /// Complete the drain in the SAME transaction as the original operation's
    /// final mutation/receipt/audit. Call only after fresh operator authorization.
    /// Failure or rollback retains the deny. A completed retry is read-only.
    /// This does not authenticate the operator or supply a remote drain ACK.
    pub fn complete_publication_drain_in(
        tx: &Transaction<'_>,
        drain: &PublicationDrain,
    ) -> Result<()> {
        writer(tx)?;
        if exact_drain(tx, drain)? {
            return Ok(());
        }
        let changed = tx.execute(
            "UPDATE proto_publication_drains SET completed=1 WHERE operation=?1 AND digest=?2
             AND NOT EXISTS(SELECT 1 FROM proto_publications WHERE active=1)",
            params![drain.operation, drain.digest],
        )?;
        if changed != 1 {
            return Err(AuthorityError::ResourceExhausted);
        }
        Ok(())
    }

    /// Register one invocation under its exact current-authority writer fence.
    /// `owner_incarnation` is a fresh process-owner nonce, never a recycled PID;
    /// `custody_sha256` binds the immutable original tuple retained by the caller.
    /// Neither digest possession nor registration grants disclosure authority.
    ///
    /// `authorize` must be bounded synchronous checks in THIS transaction, sample
    /// trusted clocks afresh, and never call back into this Authority. It runs at
    /// registration AND immediately before every actual write/FIN poll. Returning
    /// Ok without actual provider/receiver authority is NOT private qualification.
    /// The returned Arc must move into the actual transport's ordered reset owner;
    /// retaining an extra clone conservatively delays mutation completion.
    pub fn register_publication(
        &self,
        owner_incarnation: &str,
        custody_sha256: &str,
        authorize: impl Fn(&Transaction<'_>) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Arc<DurablePublication>> {
        self.register_publication_mode(owner_incarnation, custody_sha256, authorize, true)
    }

    /// Register before the actual transport can own the returned worker output.
    /// Dropping an unattached result MUST retain the durable active obligation:
    /// its separate responder stream may not have reset yet. Only the transport's
    /// reset-before-retirement owner may acknowledge attachment.
    pub fn register_publication_pending_transport(
        &self,
        owner_incarnation: &str,
        custody_sha256: &str,
        authorize: impl Fn(&Transaction<'_>) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Arc<DurablePublication>> {
        self.register_publication_mode(owner_incarnation, custody_sha256, authorize, false)
    }

    fn register_publication_mode(
        &self,
        owner_incarnation: &str,
        custody_sha256: &str,
        authorize: impl Fn(&Transaction<'_>) -> Result<()> + Send + Sync + 'static,
        transport_attached: bool,
    ) -> Result<Arc<DurablePublication>> {
        if !hex32(owner_incarnation) || !hex32(custody_sha256) {
            return Err(AuthorityError::InvalidArgument);
        }
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        no_pending(&tx)?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get(0),
        )?;
        let retained: i64 =
            tx.query_row("SELECT count(*) FROM proto_publications", [], |r| r.get(0))?;
        if count >= 128 || retained >= MAX_RETAINED_PUBLICATIONS {
            return Err(AuthorityError::ResourceExhausted);
        }
        authorize(&tx)?;
        let id = hex::encode(SecretKey::generate().to_bytes());
        tx.execute(
            "INSERT INTO proto_publications VALUES(?1,?2,?3,1)",
            params![id, owner_incarnation, custody_sha256],
        )?;
        tx.commit()?;
        Ok(Arc::new(DurablePublication {
            authority: self.clone(),
            id,
            authorize: Arc::new(authorize),
            refused: Arc::new(AtomicBool::new(false)),
            transport_attached: AtomicBool::new(transport_attached),
        }))
    }
}

type Authorize = dyn Fn(&Transaction<'_>) -> Result<()> + Send + Sync;
/// Invocation-owned durable local registration. Last-drop retirement is valid
/// ONLY after its real transport reset/normal ACK, as required by ReplyPublication.
/// It is not Clone and exposes no arbitrary registration-retirement API.
pub struct DurablePublication {
    authority: Authority,
    id: String,
    authorize: Arc<Authorize>,
    refused: Arc<AtomicBool>,
    transport_attached: AtomicBool,
}
impl DurablePublication {
    fn current(db: &Connection, id: &str) -> Result<()> {
        no_pending(db)?;
        let active: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_publications WHERE id=?1 AND active=1)",
            [id],
            |r| r.get(0),
        )?;
        if active {
            Ok(())
        } else {
            Err(AuthorityError::PermissionDenied)
        }
    }
}
impl ReplyPublication for DurablePublication {
    fn transport_attached(&self) {
        self.transport_attached.store(true, Ordering::Release);
    }
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        // Sticky worker-side refusal, including unwinding: an awaiter can be
        // abandoned while a blocking worker still owns the real stream.
        struct RefuseOnFailure<'a>(&'a AtomicBool, bool);
        impl Drop for RefuseOnFailure<'_> {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.store(true, Ordering::Release);
                }
            }
        }
        let mut verdict = RefuseOnFailure(&self.refused, false);
        let mut state = self.authority.0.lock().map_err(|_| PublicationRefused)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PublicationRefused)?;
        if self.refused.load(Ordering::Acquire) {
            return Err(PublicationRefused);
        }
        Self::current(&tx, &self.id).map_err(|_| PublicationRefused)?;
        (self.authorize)(&tx).map_err(|_| PublicationRefused)?;
        if self.refused.load(Ordering::Acquire) {
            return Err(PublicationRefused);
        }
        poll()?;
        tx.commit().map_err(|_| PublicationRefused)?;
        verdict.1 = true;
        Ok(())
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            static CHECKS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
            let checks = CHECKS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(16)));
            loop {
                if self.refused.load(Ordering::Acquire) {
                    return;
                }
                // The freshness deadline includes permit and blocking-pool waits.
                let result = tokio::time::timeout(Duration::from_millis(250), async {
                    let permit = checks
                        .clone()
                        .acquire_owned()
                        .await
                        .map_err(|_| AuthorityError::Storage)?;
                    // The worker retains capacity even when its waiter times out.
                    // Capture a separate Arc's needed fields, not a borrowed self.
                    let authority = self.authority.clone();
                    let id = self.id.clone();
                    let authorize = self.authorize.clone();
                    let refused = self.refused.clone();
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        // Publish failures in this worker, not only its possibly
                        // abandoned awaiter. A late success never clears denial.
                        struct Verdict(Arc<AtomicBool>, bool);
                        impl Drop for Verdict {
                            fn drop(&mut self) {
                                if !self.1 {
                                    self.0.store(true, Ordering::Release);
                                }
                            }
                        }
                        let mut verdict = Verdict(refused, false);
                        let mut state = authority.0.lock().map_err(|_| AuthorityError::Storage)?;
                        let tx = state
                            .db
                            .transaction_with_behavior(TransactionBehavior::Immediate)?;
                        Self::current(&tx, &id)?;
                        authorize(&tx)?;
                        verdict.1 = true;
                        Ok::<(), AuthorityError>(())
                    })
                    .await
                    .map_err(|_| AuthorityError::Storage)?
                })
                .await;
                if !matches!(result, Ok(Ok(()))) {
                    self.refused.store(true, Ordering::Release);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
    }
}
impl Drop for DurablePublication {
    fn drop(&mut self) {
        if !self.transport_attached.load(Ordering::Acquire) {
            // An abandoned handler/queued registration worker does not own its
            // responder's reset ordering. Leave the obligation active forever,
            // rather than racing that separate stream's eventual Drop.
            return;
        }
        // The actual transport resets before releasing this registration. Failed
        // persistence deliberately leaves an outstanding obligation after reopen.
        // Never infer a drain from PID death, elapsed time or missing notifications.
        let authority = self.authority.clone();
        let id = self.id.clone();
        let retire = move || {
            if let Ok(state) = authority.0.lock() {
                let _ = state.db.execute(
                    "UPDATE proto_publications SET active=0 WHERE id=?1 AND active=1",
                    [&id],
                );
            }
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            static RETIREMENTS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
            let slots = RETIREMENTS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(128)));
            if let Ok(permit) = slots.clone().try_acquire_owned() {
                runtime.spawn_blocking(move || {
                    let _permit = permit;
                    retire();
                });
            }
            // Saturation deliberately leaves the durable obligation outstanding.
        } else {
            // Synchronous local use has no reactor to block.
            retire();
        }
    }
}
