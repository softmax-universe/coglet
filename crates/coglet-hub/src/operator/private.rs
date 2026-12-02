//! ADR-0047 private observation custody. These are trusted storage primitives,
//! NOT authorization APIs: the service must intersect current identity, scope,
//! policy and clock before admission, credit, commit and every disclosure.
use super::{PeerIdentity, Request, valid_current};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A read contains at most 65536 UTF-8 bytes; JSON may escape EACH byte as
/// six ASCII bytes (e.g. U+0000). Tail hex needs only twice its decoded size.
/// Reserve the larger bound, including fixed fields, before permanent admission.
pub const RESULT_BOUND: u64 = 6 * 65536 + 1024;

/// Original trusted local mapping and downstream authority pins. The service
/// computes policy_sha256 from its exact protected observation provisioning;
/// it is not a caller-supplied digest. Epoch identifies its monotonic clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationBasis {
    pub actor: String,
    pub grant_generation: u64,
    pub delegation_generation: u64,
    pub policy_sha256: String,
    pub monotonic_epoch: String,
}
impl ObservationBasis {
    fn valid(&self) -> bool {
        super::valid("source-id", &json!(self.actor))
            && self.policy_sha256.len() == 64
            && self
                .policy_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && self.monotonic_epoch.len() == 32
            && self
                .monotonic_epoch
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

/// No private content: persisted before downstream dispatch and never replaced
/// by retry timeout/mapping changes. An unprovable epoch requires unavailable
/// terminalization, NOT resampling or reconstruction of a fresh deadline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationAdmission {
    pub basis: ObservationBasis,
    pub first_timeout_ms: u64,
    pub admitted_ms: u64,
    pub deadline_ms: u64,
    pub child_id: String,
}
impl ObservationAdmission {
    /// Whole remaining milliseconds; a mismatched/missing trusted epoch is not
    /// a fresh interval. A backwards clock also fails closed.
    pub fn remaining_ms(&self, epoch: &str, now_ms: u64) -> Option<u64> {
        if epoch != self.basis.monotonic_epoch || now_ms < self.admitted_ms {
            return None;
        }
        self.deadline_ms.checked_sub(now_ms)
    }
}

pub(crate) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS operator_private(
        uid INTEGER NOT NULL, id TEXT NOT NULL, device TEXT NOT NULL, target TEXT NOT NULL,
        reserved INTEGER NOT NULL, payload TEXT,
        state TEXT NOT NULL CHECK(state IN ('reserved','committed','released','purged')),
        PRIMARY KEY(uid,id));
        CREATE TABLE IF NOT EXISTS operator_observations(
        uid INTEGER NOT NULL, id TEXT NOT NULL, admission TEXT NOT NULL,
        PRIMARY KEY(uid,id));
        CREATE TABLE IF NOT EXISTS operator_observation_policy(
        uid INTEGER NOT NULL, device TEXT NOT NULL, target TEXT NOT NULL,
        digest TEXT NOT NULL, PRIMARY KEY(uid,device,target));",
    )?;
    Ok(())
}

fn valid_observation(request: &Request, result: &Value) -> bool {
    match request.value()["op"].as_str() {
        Some("manage.read") => {
            valid_current("hub-read-result", result)
                && result["text"].as_str().is_some_and(|t| {
                    t.len()
                        <= request.value()["params"]["read"]["limit"]
                            .as_u64()
                            .unwrap_or(0) as usize
                })
        }
        Some("manage.tail_log") => {
            let Some(o) = result.as_object().filter(|o| o.len() == 2) else {
                return false;
            };
            let (Some(hex), Some(next)) = (
                o.get("hex").and_then(Value::as_str),
                o.get("next_offset").and_then(Value::as_u64),
            ) else {
                return false;
            };
            hex.len() <= 2 * 65536
                && hex.len() % 2 == 0
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && request.value()["params"]["tail"]["from_offset"]
                    .as_u64()
                    .and_then(|f| f.checked_add((hex.len() / 2) as u64))
                    .is_some_and(|end| end == next)
        }
        _ => false,
    }
}

/// Lookup ONLY: unlike operator_admit, this must never allocate an unknown ID.
fn saved_in(db: &rusqlite::Connection, uid: u32, request: &Request) -> Result<Value> {
    if !request.is_attach() {
        return Err(Error::Invalid);
    }
    let id = request.value()["operation_id"]
        .as_str()
        .ok_or(Error::Invalid)?;
    let (intent, response): (Vec<u8>, String) = db
        .query_row(
            "SELECT intent,response FROM operator_operations WHERE uid=?1 AND id=?2",
            params![uid, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    if intent != request.intent()? {
        return Err(Error::Conflict(0));
    }
    Ok(serde_json::from_str(&response)?)
}

impl Store {
    /// Single FULL/WAL admission commit: permanent ID/digest/audit, bounded quota,
    /// original authority pins, first deadline, and deterministic child identity.
    /// Capacity/audit/pin failure rolls back EVERYTHING, including the local ID.
    /// Call only after fresh trusted authorization and worker-slot reservation.
    pub fn attach_admit(
        &mut self,
        peer: PeerIdentity,
        request: &Request,
        basis: &ObservationBasis,
        admitted_ms: u64,
        quota: u64,
    ) -> Result<Value> {
        if !request.is_attach() || !basis.valid() {
            return Err(Error::Invalid);
        }
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let timeout = request.value()["timeout_ms"]
            .as_u64()
            .ok_or(Error::Invalid)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        #[cfg(feature = "private-ownership-foundation")]
        Self::private_attach_guard_in(
            &tx,
            request.value()["params"]["target"]
                .as_str()
                .ok_or(Error::Invalid)?,
        )?;
        let old: Option<String> = tx
            .query_row(
                "SELECT admission FROM operator_observations WHERE uid=?1 AND id=?2",
                params![peer.uid, id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = old {
            let old: ObservationAdmission = serde_json::from_str(&old)?;
            if old.basis != *basis {
                return Err(Error::Denied);
            }
            return saved_in(&tx, peer.uid, request);
        }
        // Never silently adopt predecessor partial admission or another method's
        // ID. Existing records keep their original immutable custody.
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM operator_operations WHERE uid=?1 AND id=?2)",
            params![peer.uid, id],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Denied);
        }
        let used: i64 = tx.query_row(
            "SELECT coalesce(sum(reserved),0) FROM operator_private",
            [],
            |r| r.get(0),
        )?;
        let used = u64::try_from(used).map_err(|_| Error::Invalid)?;
        if used.checked_add(RESULT_BOUND).is_none_or(|n| n > quota) {
            return Err(Error::Full);
        }
        let deadline_ms = admitted_ms.checked_add(timeout).ok_or(Error::Invalid)?;
        let child_hash = Sha256::digest(format!("local-2/observation/{}/{id}", peer.uid));
        let admission = ObservationAdmission {
            basis: basis.clone(),
            first_timeout_ms: timeout,
            admitted_ms,
            deadline_ms,
            child_id: hex::encode(&child_hash[..16]),
        };
        let response = super::admit_in(&tx, peer, request, None)?;
        tx.execute(
            "INSERT INTO operator_observations VALUES(?1,?2,?3)",
            params![peer.uid, id, serde_json::to_string(&admission)?],
        )?;
        let p = &request.value()["params"];
        tx.execute(
            "INSERT INTO operator_private VALUES(?1,?2,?3,?4,?5,NULL,'reserved')",
            params![
                peer.uid,
                id,
                p["device"].as_str().ok_or(Error::Invalid)?,
                p["target"].as_str().ok_or(Error::Invalid)?,
                RESULT_BOUND as i64
            ],
        )?;
        tx.commit()?;
        Ok(response)
    }

    /// Retrieve only already admitted original pins (not an authorization API).
    pub fn attach_admission(&self, uid: u32, request: &Request) -> Result<ObservationAdmission> {
        saved_in(&self.db, uid, request)?;
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT admission FROM operator_observations WHERE uid=?1 AND id=?2",
                params![
                    uid,
                    request.value()["operation_id"]
                        .as_str()
                        .ok_or(Error::Invalid)?
                ],
                |r| r.get(0),
            )
            .optional()?;
        Ok(serde_json::from_str(&text.ok_or(Error::Denied)?)?)
    }

    /// Atomic result+receipt commit after the service rechecks ORIGINAL basis,
    /// scope and deadline. Raw receipt/audit never includes observation bytes.
    pub fn attach_commit(&mut self, uid: u32, request: &Request, result: Value) -> Result<Value> {
        let response = saved_in(&self.db, uid, request)?;
        if response["receipt"]["state"] != "queued" {
            return Err(Error::Denied);
        }
        if !valid_observation(request, &result) {
            return Err(Error::Invalid);
        }
        let payload = serde_json::to_string(&result)?;
        let size = u64::try_from(payload.len()).map_err(|_| Error::Full)?;
        if size > RESULT_BOUND {
            return Err(Error::Full);
        }
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        // Tests force a second SQLite owner to terminalize after the optimistic
        // read. No hook, fault switch or synchronization cost in production.
        #[cfg(test)]
        tests::before_commit();
        let mut committed_here = false;
        let mut response = self.operator_terminal(uid, request, "applied", None, |tx| {
            #[cfg(feature = "private-ownership-foundation")]
            Self::private_attach_guard_in(
                tx,
                request.value()["params"]["target"]
                    .as_str()
                    .ok_or(Error::Invalid)?,
            )?;
            let n = tx.execute(
                "UPDATE operator_private SET payload=?3,reserved=?4,state='committed' \
                 WHERE uid=?1 AND id=?2 AND state='reserved' AND ?4<=reserved",
                params![uid, id, payload, size as i64],
            )?;
            if n != 1 {
                return Err(Error::Denied);
            }
            committed_here = true;
            Ok(Value::Null)
        })?;
        // Another SQLite owner may have won after the optimistic queued read.
        // Never append our uncommitted bytes to that owner's terminal receipt.
        if !committed_here {
            return Err(Error::Denied);
        }
        response["result"] = result;
        Ok(response)
    }

    /// Complete downstream errors retain code/retryable ONLY, never untrusted
    /// message/details. Failure and release of quota are one atomic commit.
    pub fn attach_fail(&mut self, uid: u32, request: &Request, error: Value) -> Result<Value> {
        saved_in(&self.db, uid, request)?;
        if !super::valid("error", &error) {
            return Err(Error::Invalid);
        }
        let error = json!({"code":error["code"],"message":error["code"],
            "retryable":error["retryable"],"details":{}});
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let response = self.operator_terminal(uid, request, "failed", Some(error), |tx| {
            tx.execute(
                "UPDATE operator_private SET payload=NULL,reserved=0,state='released' \
                 WHERE uid=?1 AND id=?2 AND state='reserved'",
                params![uid, id],
            )?;
            Ok(Value::Null)
        })?;
        if response["receipt"]["state"] != "failed" {
            return Err(Error::Denied);
        }
        Ok(response)
    }

    /// Authorized exact retry returns ORIGINAL bytes, not a new sample. The
    /// service MUST reauthorize and compare original pins before calling this.
    pub fn attach_retrieve(&self, uid: u32, request: &Request) -> Result<Value> {
        // Keep ownership, receipt, retirement and payload reads in one SQLite
        // snapshot. This local snapshot is NOT a per-poll transport export lease.
        #[cfg(feature = "private-ownership-foundation")]
        let _snapshot =
            rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Deferred)?;
        #[cfg(feature = "private-ownership-foundation")]
        Self::private_attach_guard_in(
            &self.db,
            request.value()["params"]["target"]
                .as_str()
                .ok_or(Error::Invalid)?,
        )?;
        let mut response = saved_in(&self.db, uid, request)?;
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let purged: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM operator_private WHERE uid=?1 AND id=?2 AND state='purged')",
            params![uid,id], |r| r.get(0),
        )?;
        // Retirement is sticky independently of queued/applied/failed receipt
        // state. Reprovisioning may never turn this tombstone into retrieval.
        if purged {
            return Err(Error::Denied);
        }
        if response["receipt"]["state"] != "applied" {
            return Ok(response);
        }
        let payload: Option<Option<String>> = self
            .db
            .query_row(
                "SELECT payload FROM operator_private WHERE uid=?1 AND id=?2 AND state='committed'",
                params![uid, id],
                |r| r.get(0),
            )
            .optional()?;
        let result = serde_json::from_str(&payload.flatten().ok_or(Error::Denied)?)?;
        if !valid_observation(request, &result) {
            return Err(Error::Invalid);
        }
        response["result"] = result;
        Ok(response)
    }

    /// Lazy authority-loss discovery affects only this original observation.
    pub fn attach_purge_original(&mut self, uid: u32, request: &Request) -> Result<()> {
        saved_in(&self.db, uid, request)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE operator_private SET payload=NULL,reserved=0,state='purged' \
             WHERE uid=?1 AND id=?2 AND state IN ('reserved','committed')",
            params![
                uid,
                request.value()["operation_id"]
                    .as_str()
                    .ok_or(Error::Invalid)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted retirement convenience. Authority-update callers must instead
    /// invoke attach_purge_in inside their SAME authority transaction.
    pub fn attach_purge(&mut self, uid: u32, device: &str, target: Option<&str>) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = attach_purge_in(&tx, uid, device, target)?;
        tx.commit()?;
        Ok(n)
    }

    pub fn attach_reserved_bytes(&self) -> Result<u64> {
        let used: i64 = self.db.query_row(
            "SELECT coalesce(sum(reserved),0) FROM operator_private",
            [],
            |r| r.get(0),
        )?;
        u64::try_from(used).map_err(|_| Error::Invalid)
    }
}

/// Authority mutation seam: purge all affected local UIDs in the SAME SQLite
/// transaction as peer/grant changes. A method cut does not retire the other
/// independent observation method. Permanent receipts/intent stay untouched.
pub fn attach_purge_authority_in(
    tx: &rusqlite::Transaction<'_>,
    device: &str,
    target: Option<&str>,
    method: Option<&str>,
) -> Result<u64> {
    let n = tx.execute(
        "UPDATE operator_private SET payload=NULL,reserved=0,state='purged' \
         WHERE device=?1 AND (?2 IS NULL OR target=?2) \
         AND state IN ('reserved','committed') AND (?3 IS NULL OR EXISTS( \
           SELECT 1 FROM operator_operations o WHERE o.uid=operator_private.uid \
           AND o.id=operator_private.id AND json_extract(o.response,'$.op')=?3))",
        params![device, target, method],
    )?;
    crate::audit(
        tx,
        json!({"method":"operator.attach_authority_purge","device":device,"target":target,"op":method,"rows":n}),
    )?;
    Ok(n as u64)
}

/// Delete active bytes/reservations atomically with local authority replacement.
/// Keep permanent original admission, receipt and ID/digest tombstones.
pub fn attach_purge_in(
    tx: &rusqlite::Transaction<'_>,
    uid: u32,
    device: &str,
    target: Option<&str>,
) -> Result<u64> {
    let n = tx.execute(
        "UPDATE operator_private SET payload=NULL,reserved=0,state='purged' \
         WHERE uid=?1 AND device=?2 AND (?3 IS NULL OR target=?3) \
         AND state IN ('reserved','committed')",
        params![uid, device, target],
    )?;
    crate::audit(
        tx,
        json!({"method":"operator.attach_purge","uid":uid,"device":device,"target":target,"rows":n}),
    )?;
    Ok(n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    thread_local! {
        // A deterministic interleave across actual independent SQLite owners.
        static BEFORE_COMMIT: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
    }
    pub(super) fn before_commit() {
        let hook = BEFORE_COMMIT.with(|h| h.borrow_mut().take());
        if let Some(hook) = hook {
            hook();
        }
    }
    fn terminal_race(failure_wins: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let request = Request::parse(
            &serde_json::to_vec(&json!({
                "version":"local-2","operation_id":"ab".repeat(16),"timeout_ms":100,
                "op":"manage.tail_log","params":{"device":"11".repeat(32),
                "target":format!("coglet:{}","22".repeat(32)),"tail":{"from_offset":0}}
            }))
            .unwrap(),
        )
        .unwrap();
        let basis = ObservationBasis {
            actor: format!("coglet:{}", "33".repeat(32)),
            grant_generation: 1,
            delegation_generation: 1,
            policy_sha256: "44".repeat(32),
            monotonic_epoch: "55".repeat(16),
        };
        let mut a = Store::open(&path).unwrap();
        a.attach_admit(
            PeerIdentity {
                uid: 7,
                gid: None,
                pid: None,
            },
            &request,
            &basis,
            1000,
            RESULT_BOUND,
        )
        .unwrap();
        let mut b = Store::open(&path).unwrap();
        let r = request.clone();
        BEFORE_COMMIT.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            if failure_wins {
                b.attach_fail(7,&r,json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}})).unwrap();
            } else {
                b.attach_commit(7,&r,json!({"hex":"62","next_offset":1})).unwrap();
            }
        })));
        // a sees QUEUED, then b commits its actual API transition before a's
        // terminal transaction. The loser MUST NOT disclose its own byte 0x61.
        assert!(
            a.attach_commit(7, &request, json!({"hex":"61","next_offset":1}))
                .is_err()
        );
        let retained = a.attach_retrieve(7, &request).unwrap();
        if failure_wins {
            assert_eq!(retained["receipt"]["state"], "failed");
            assert!(retained["result"].is_null());
        } else {
            assert_eq!(retained["receipt"]["state"], "applied");
            assert_eq!(retained["result"], json!({"hex":"62","next_offset":1}));
            assert!(a.attach_fail(7,&request,json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}})).is_err());
            assert_eq!(a.attach_retrieve(7, &request).unwrap(), retained);
        }
        drop(a);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.attach_retrieve(7, &request).unwrap(), retained);
    }
    #[test]
    fn operator_attach_commit_loses_to_original_commit() {
        terminal_race(false);
    }
    #[test]
    fn operator_attach_commit_loses_to_terminal_failure() {
        terminal_race(true);
    }
}
