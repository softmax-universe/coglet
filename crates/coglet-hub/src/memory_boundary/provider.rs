//! Sole-Store synchronous provider composition, not an installed serving path.
//!
//! No production `RemainingAuthority` implementation exists yet: the authenticated
//! original child/current runtime/Work/nested-clock join is still required.
//! Neither this module nor its synthetic-authority tests enable private ingress.
//! Run on ONE bounded blocking worker, retaining capacity until this call and all
//! fd/buffer destructors return. Secret lookup is outside every Store writer.
#![allow(dead_code)] // Unwired until the remaining installed authority is qualified.
mod driver;
use super::{publication::authorize_in, *};
use crate::operator::service::CurrentSession;
use coglet_llm::{
    Call,
    http::{Api, HttpConfig, SecretStore, pool::Prepared},
    pool_http::{Control, Error as TransportError, Gate, Phase},
    transaction::{self, Claim},
};

/// Trusted-local, non-wire contract for the STILL MISSING installed authority.
///
/// # Safety
/// Implementors must authenticate original child completion and exact retained
/// runtime/epoch/Session/head/command/WAL identity; require BOTH independently
/// current parent+child/full retained union, Work cancellation/deadlines, process
/// and supervised nested clocks, and synchronous revoke/drain under THIS writer.
/// Each invocation is a fresh check, not a cached lease. No Store reentry, RPC,
/// blocking work or deferred I/O may occur here. Metadata-only pins must bind the
/// original identities durably at claim. Synthetic implementations belong only in
/// tests and confer no installed/private/provider qualification.
unsafe trait RemainingAuthority {
    fn check(&mut self, tx: &Transaction<'_>, phase: Phase) -> Result<()>;
    fn pins(&self) -> Result<serde_json::Value>;
}

/// One trusted service's fixed concurrency budget. Acquire before preparation
/// and retain until all synchronous socket/buffer destructors have finished.
struct Capacity {
    slots: tokio::sync::Semaphore,
}
impl Capacity {
    fn new(limit: usize) -> Result<Self> {
        if !(1..=128).contains(&limit) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            slots: tokio::sync::Semaphore::new(limit),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    /// No new claim committed by THIS invocation. This does not erase an
    /// existing original-ID exposure or grant permission to resend/rebind.
    #[error("provider refused before new claim")]
    NotClaimed,
    /// Original full exposure stays uncertain, even if preparation failed or no
    /// syscall ran. This is NEVER authority to retry, rebind, or allocate a new ID.
    #[error("original provider attempt requires reconciliation")]
    Uncertain,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Retained,
    /// Administrative observation only: no receipt bytes or consumption lease.
    Existing,
}

fn not_claimed<T>(_: T) -> RunError {
    RunError::NotClaimed
}
fn ledger_audit(
    conn: &Connection,
    method: &str,
    call: &Call,
    intent: &Intent,
) -> std::result::Result<(), String> {
    let raw = serde_json::to_string(
        &json!({"method":method,"target":call.coglet,"operation_id":intent.id}),
    )
    .map_err(|_| "provider audit encoding")?;
    if conn
        .execute("INSERT INTO audit(record) VALUES(?1)", [raw])
        .map_err(|_| "provider audit storage")?
        != 1
    {
        return Err("provider audit suppressed".into());
    }
    Ok(())
}
fn denied<T>(_: T) -> TransportError {
    TransportError::Denied
}
fn binding(config: &HttpConfig, authority: &impl RemainingAuthority) -> Result<String> {
    config.validate_loopback().map_err(|_| Error::Denied)?;
    let timeout_ns = u64::try_from(config.timeout.as_nanos()).map_err(|_| Error::Denied)?;
    // Opaque secret reference only, NEVER fetched credential bytes.
    Ok(serde_json::to_string(&json!({
        "version":1,"api":match config.api {Api::OpenAi=>"openai",Api::Anthropic=>"anthropic"},
        "endpoint":config.endpoint,"model":config.model,"secret_name":config.secret_name,
        "max_output_tokens":config.max_output_tokens,"max_prompt_bytes":config.max_prompt_bytes,
        "input_micro_per_token":config.input_micro_per_token,
        "output_micro_per_token":config.output_micro_per_token,"timeout_ns":timeout_ns,
        "original":authority.pins()?
    }))?)
}
fn exact(tx: &Transaction<'_>, call: &Call, binding: &str) -> Result<()> {
    let retained: Option<String> = tx
        .query_row(
            "SELECT body FROM scoped_provider_calls_v1 WHERE target=?1 AND id=?2",
            params![
                call.coglet,
                call.request["id"].as_str().ok_or(Error::Denied)?
            ],
            |row| row.get(0),
        )
        .optional()?;
    if retained.as_deref() != Some(binding) {
        return Err(Error::Denied);
    }
    transaction::require_uncertain(tx, call).map_err(|_| Error::Denied)?;
    Ok(())
}
fn initialize(tx: &mut Transaction<'_>) -> Result<()> {
    transaction::initialize(tx).map_err(|_| Error::Denied)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS scoped_provider_calls_v1(target TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(target,id)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS scoped_provider_calls_v1_u BEFORE UPDATE ON scoped_provider_calls_v1 BEGIN SELECT RAISE(ABORT,'immutable provider binding'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_provider_calls_v1_d BEFORE DELETE ON scoped_provider_calls_v1 BEGIN SELECT RAISE(ABORT,'immutable provider binding'); END;
        CREATE TRIGGER IF NOT EXISTS scoped_provider_calls_v1_i BEFORE INSERT ON scoped_provider_calls_v1 WHEN EXISTS(SELECT 1 FROM scoped_provider_calls_v1 WHERE target=NEW.target AND id=NEW.id) BEGIN SELECT RAISE(ABORT,'immutable provider binding'); END;")?;
    Ok(())
}
/// A mutable retained runtime must stay the ORIGINAL owner through every check.
/// Re-observation may update internal runtime caches, but must not switch the
/// immutable child/epoch/head/request binding before or inside authorization.
fn remaining(
    authority: &mut impl RemainingAuthority,
    tx: &Transaction<'_>,
    phase: Phase,
    binding: &str,
) -> Result<()> {
    let retained: serde_json::Value = serde_json::from_str(binding)?;
    let original = retained.get("original").ok_or(Error::Denied)?;
    if &authority.pins()? != original {
        return Err(Error::Denied);
    }
    authority.check(tx, phase)?;
    if &authority.pins()? != original {
        return Err(Error::Denied);
    }
    Ok(())
}
struct Owner<'a, A> {
    store: &'a mut Store,
    session: &'a CurrentSession,
    witness: &'a Witness,
    intent: &'a Intent,
    call: &'a Call,
    binding: &'a str,
    authority: &'a mut A,
    clock: &'a dyn Fn() -> Option<u64>,
}
impl<A: RemainingAuthority> Gate for Owner<'_, A> {
    type Writer<'writer> = Transaction<'writer>;
    fn with_writer<T>(
        &mut self,
        phase: Phase,
        control: &Control<'_>,
        callback: impl FnOnce(&mut Self::Writer<'_>) -> coglet_llm::pool_http::Result<T>,
    ) -> coglet_llm::pool_http::Result<T> {
        control.check()?;
        // Store busy timeout bounds acquisition; Control is resampled immediately
        // after it. Lock order is ALWAYS Store -> Session registry. No async lock.
        let mut tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(denied)?;
        self.session.try_with_selected(control, |selected| {
            if selected.local() != self.witness.hub || selected.peer() != self.witness.device {
                return Err(TransportError::Denied);
            }
            control.check()?;
            exact(&tx, self.call, self.binding).map_err(denied)?;
            remaining(self.authority, &tx, phase, self.binding).map_err(denied)?;
            authorize_in(&tx, self.witness, self.intent, (self.clock)()).map_err(denied)?;
            control.check()?;
            let result = callback(&mut tx)?;
            remaining(self.authority, &tx, phase, self.binding).map_err(denied)?;
            authorize_in(&tx, self.witness, self.intent, (self.clock)()).map_err(denied)?;
            // Retain changes uncertain -> terminal inside THIS transaction; exact
            // is deliberately checked before callback, not after settlement.
            audit(
                &tx,
                json!({"method":"memory.provider.poll","target":self.call.coglet,
                "operation_id":self.intent.id,"phase":format!("{phase:?}")}),
            )
            .map_err(denied)?;
            control.check()?;
            tx.commit().map_err(denied)?;
            Ok(result)
        })
    }
}

/// No public constructor or production caller until RemainingAuthority exists.
/// Claim uncertainty BEFORE preparation/provider I/O; no re-dispatch on an
/// existing ID in any state. Success returns no reply bytes/renewable capability.
#[allow(clippy::too_many_arguments)]
fn run(
    capacity: &Capacity,
    store: &mut Store,
    session: &CurrentSession,
    witness: &Witness,
    intent: &Intent,
    call: &Call,
    config: HttpConfig,
    secrets: &mut impl SecretStore,
    control: &Control<'_>,
    authority: &mut impl RemainingAuthority,
    clock: &dyn Fn() -> Option<u64>,
) -> std::result::Result<Outcome, RunError> {
    let _slot = capacity.slots.try_acquire().map_err(not_claimed)?;
    execute(
        store, session, witness, intent, call, config, secrets, control, authority, clock,
    )
}

/// Synchronous core. Call only while the owning service's admission slot and
/// exclusive invocation resources remain retained. The driver owns both before
/// spawning; the borrowed convenience wrapper above reserves before entry.
#[allow(clippy::too_many_arguments)]
fn execute(
    store: &mut Store,
    session: &CurrentSession,
    witness: &Witness,
    intent: &Intent,
    call: &Call,
    config: HttpConfig,
    secrets: &mut impl SecretStore,
    control: &Control<'_>,
    authority: &mut impl RemainingAuthority,
    clock: &dyn Fn() -> Option<u64>,
) -> std::result::Result<Outcome, RunError> {
    control.check().map_err(not_claimed)?;
    if call.coglet != witness.target
        || call.request["correlation_id"] != intent.id
        || intent.purpose
            != (Purpose::ProviderDisclosure {
                provider: call.provider.clone(),
            })
        || call.ceiling < config.validate_loopback().map_err(not_claimed)?
    {
        return Err(RunError::NotClaimed);
    }
    let pins = binding(&config, authority).map_err(not_claimed)?;
    let mut tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(not_claimed)?;
    let committing_new_claim = std::cell::Cell::new(false);
    let claim = session
        .try_with_selected(control, |selected| {
            if selected.local() != witness.hub || selected.peer() != witness.device {
                return Err(TransportError::Denied);
            }
            initialize(&mut tx).map_err(denied)?;
            remaining(authority, &tx, Phase::Connect, &pins).map_err(denied)?;
            let now = clock();
            authorize_in(&tx, witness, intent, now).map_err(denied)?;
            let now_ms = now
                .and_then(|n| n.checked_mul(1000))
                .ok_or(TransportError::Denied)?;
            let claimed = transaction::claim(&mut tx, call, now_ms, |conn| {
                let n = conn
                    .execute(
                        "INSERT INTO scoped_provider_calls_v1(target,id,body) VALUES(?1,?2,?3)",
                        params![call.coglet, call.request["id"].as_str().ok_or("id")?, pins],
                    )
                    .map_err(|_| "provider binding storage")?;
                if n != 1 {
                    return Err("provider binding suppressed".into());
                }
                ledger_audit(conn, "memory.provider.claim", call, intent)
            })
            .map_err(denied)?;
            // Existing IDs still require EXACT immutable host configuration. No new
            // receipt or I/O follows either AlreadyClaimed or Terminal.
            let retained: String = tx
                .query_row(
                    "SELECT body FROM scoped_provider_calls_v1 WHERE target=?1 AND id=?2",
                    params![
                        call.coglet,
                        call.request["id"].as_str().ok_or(TransportError::Denied)?
                    ],
                    |r| r.get(0),
                )
                .map_err(denied)?;
            if retained != pins {
                return Err(TransportError::Denied);
            }
            remaining(authority, &tx, Phase::Connect, &pins).map_err(denied)?;
            authorize_in(&tx, witness, intent, clock()).map_err(denied)?;
            control.check()?;
            committing_new_claim.set(claimed == Claim::NewlyClaimed);
            tx.commit().map_err(denied)?;
            Ok(claimed)
        })
        .map_err(|_| {
            if committing_new_claim.get() {
                RunError::Uncertain
            } else {
                RunError::NotClaimed
            }
        })?;
    if claim != Claim::NewlyClaimed {
        return Ok(Outcome::Existing);
    }
    // All following errors retain the committed full original exposure. Never
    // classify post-claim errors as zero bytes/billing, even before first syscall.
    let uncertain = |_| RunError::Uncertain;
    let prepared = Prepared::new(config, call, secrets).map_err(uncertain)?;
    let mut owner = Owner {
        store,
        session,
        witness,
        intent,
        call,
        binding: &pins,
        authority,
        clock,
    };
    prepared
        .dispatch(&mut owner, control, |tx, completion| {
            transaction::settle(tx, call, completion, |conn| {
                ledger_audit(conn, "memory.provider.retain", call, intent)
            })
            .map_err(denied)
        })
        .map_err(uncertain)?;
    Ok(Outcome::Retained)
}

#[cfg(test)]
mod tests;
