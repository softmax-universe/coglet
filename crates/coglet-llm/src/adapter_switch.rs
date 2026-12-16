//! Optional, host-local mock inference tool; NOT a new ABI or router operation.
//!
//! The trusted embedding host supplies current exact grants, pinned publisher key,
//! route and bundle bytes. No downloads, real weight loading or provider calls occur.
//! One journal belongs to one coglet inference session. The mock's entire state is
//! derived from committed rows, so a failed write cannot leave unjournaled weights.
use crate::{Result, db};
use ed25519_dalek::VerifyingKey;
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, path::Path};

/// Signed bundle metadata. Sign `signing_bytes`, binding both id and content hash.
pub struct Bundle {
    pub id: String,
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
    pub signature: [u8; 64],
}

/// Domain-separated, unambiguous Ed25519 message; no custom signature algorithm.
pub fn signing_bytes(id: &str, sha256: &[u8; 32]) -> Vec<u8> {
    let mut message = b"coglet-llm.adapter-bundle.v1\0".to_vec();
    message.extend_from_slice(&(id.len() as u64).to_be_bytes());
    message.extend_from_slice(id.as_bytes());
    message.extend_from_slice(sha256);
    message
}

/// Immutable verified bundle set. No caller can insert an unchecked entry.
pub struct Allowlist(BTreeMap<String, [u8; 32]>);
impl Allowlist {
    pub fn verify(publisher: [u8; 32], bundles: Vec<Bundle>) -> Result<Self> {
        let key = VerifyingKey::from_bytes(&publisher).map_err(|_| "invalid publisher key")?;
        let mut approved = BTreeMap::new();
        for bundle in bundles {
            valid_id(&bundle.id)?;
            let actual: [u8; 32] = Sha256::digest(&bundle.bytes).into();
            if actual != bundle.sha256 {
                return Err("adapter hash mismatch".into());
            }
            coglet_common::signing::verify_domain_separated(
                &key,
                &signing_bytes(&bundle.id, &bundle.sha256),
                &bundle.signature,
            )
            .map_err(|_| "unapproved adapter signature")?;
            if approved.insert(bundle.id, actual).is_some() {
                return Err("duplicate adapter id".into());
            }
        }
        Ok(Self(approved))
    }
}

fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("invalid adapter id".into());
    }
    Ok(())
}

/// Trusted route policy, never selected from an untrusted tool argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockRoute {
    pub base_model: String,
    pub hot_swap: bool,
    /// Deterministic simulated latency, not a real-backend performance claim.
    pub switch_latency_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchRecord {
    pub step_id: u64,
    pub adapter_id: String,
    pub adapter_sha: [u8; 32],
    pub latency_ms: u32,
    /// Unsupported routes retain base-model prompting and never activate weights.
    pub fallback: bool,
}

/// Mock inference result preserves exact prompting; fallback injects no skills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockInference {
    pub base_model: String,
    pub adapter_sha: Option<[u8; 32]>,
    pub prompt: String,
}

pub struct MockSession {
    conn: Connection,
    allowlist: Allowlist,
    route: MockRoute,
    validated: RefCell<Option<Validated>>,
}

// Versions are compared ONLY on this session's private connection, after a
// transaction has acquired its snapshot. data_version detects other connections;
// total_changes detects this connection's writes (including trigger writes and
// rolled-back changes). Neither a row count nor a version from another opener
// can certify a snapshot. The cache stores only the validated committed tail.
struct Validated {
    version: i64,
    changes: u64,
    last: Option<SwitchRecord>,
}

fn data_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA main.data_version", [], |r| r.get(0))
        .map_err(db)
}

fn validated_tail(
    conn: &Connection,
    cache: &RefCell<Option<Validated>>,
    allowlist: &Allowlist,
    route: &MockRoute,
) -> Result<(i64, Option<SwitchRecord>)> {
    // PRAGMA data_version starts/uses the transaction's read snapshot. All
    // subsequent validation and selection is within that same snapshot.
    let version = data_version(conn)?;
    let changes = conn.total_changes();
    if let Some(v) = cache.borrow().as_ref() {
        if v.version == version && v.changes == changes {
            return Ok((version, v.last.clone()));
        }
    }
    cache.replace(None);
    let last = read_records(conn, allowlist, route)?.pop();
    cache.replace(Some(Validated {
        version,
        changes,
        last: last.clone(),
    }));
    Ok((version, last))
}

impl MockSession {
    /// Use a dedicated journal path per session, not the gateway database. Route
    /// identity is pinned on first open; reopening cannot reinterpret old rows.
    pub fn open(path: impl AsRef<Path>, allowlist: Allowlist, route: MockRoute) -> Result<Self> {
        if route.base_model.is_empty() {
            return Err("empty base model".into());
        }
        let mut conn = Connection::open(path).map_err(db)?;
        crate::sqlite::busy_timeout(&conn, std::time::Duration::from_secs(5)).map_err(db)?;
        crate::sqlite::wal_full(&conn).map_err(db)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS adapter_route (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                base_model TEXT NOT NULL, hot_swap INTEGER NOT NULL, latency_ms INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS adapter_switches (
                step_id INTEGER PRIMARY KEY CHECK(step_id>=0), adapter_id TEXT NOT NULL,
                adapter_sha BLOB NOT NULL, latency_ms INTEGER NOT NULL, fallback INTEGER NOT NULL);",
        ).map_err(db)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        tx.execute(
            "INSERT OR IGNORE INTO adapter_route VALUES(1,?,?,?)",
            params![route.base_model, route.hot_swap, route.switch_latency_ms],
        )
        .map_err(db)?;
        let stored: (String, bool, u32) = tx
            .query_row(
                "SELECT base_model,hot_swap,latency_ms FROM adapter_route WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(db)?;
        if stored
            != (
                route.base_model.clone(),
                route.hot_swap,
                route.switch_latency_ms,
            )
        {
            return Err("journal route mismatch".into());
        }
        tx.commit().map_err(db)?;
        let session = Self {
            conn,
            allowlist,
            route,
            validated: RefCell::new(None),
        };
        session.infer("")?;
        Ok(session)
    }

    /// Called outside guest handle with host-authenticated grants. Exact grants
    /// only: neither `lora.switch:*` nor an id prefix authorizes another bundle.
    /// Step IDs are session-local committed step indices. Repeating the same
    /// request returns its original receipt; conflicting/out-of-order steps fail.
    pub fn switch_adapter(
        &mut self,
        grants: &[&str],
        step_id: u64,
        adapter_id: &str,
    ) -> Result<SwitchRecord> {
        valid_id(adapter_id)?;
        let capability = format!("lora.switch:{adapter_id}");
        if !grants.contains(&capability.as_str()) {
            return Err("permission_denied".into());
        }
        let sha = *self
            .allowlist
            .0
            .get(adapter_id)
            .ok_or("unapproved adapter id")?;
        let step = i64::try_from(step_id).map_err(|_| "step id overflow")?;
        let record = SwitchRecord {
            step_id,
            adapter_id: adapter_id.into(),
            adapter_sha: sha,
            latency_ms: if self.route.hot_swap {
                self.route.switch_latency_ms
            } else {
                0
            },
            fallback: !self.route.hot_swap,
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db)?;
        let (version, last) = validated_tail(&tx, &self.validated, &self.allowlist, &self.route)?;
        if last.as_ref().is_some_and(|r| r.step_id >= step_id) {
            let old = read_step(&tx, step, &self.allowlist, &self.route)?;
            return match old {
                Some(old) if old == record => Ok(old),
                Some(_) => Err("step conflict".into()),
                None => Err("out-of-order step".into()),
            };
        }
        // Invalidate before any attempted write: total_changes includes rolled
        // back trigger work, and errors must never publish an uncommitted tail.
        self.validated.replace(None);
        let before = tx.total_changes();
        let changed = tx
            .execute(
                "INSERT INTO adapter_switches VALUES(?,?,?,?,?)",
                params![
                    step,
                    record.adapter_id,
                    record.adapter_sha.as_slice(),
                    record.latency_ms,
                    record.fallback
                ],
            )
            .map_err(db)?;
        if changed != 1 {
            return Err("switch journal write suppressed".into());
        }
        // Do not certify just our input: triggers may suppress, replace, delete
        // or mutate historical rows. Only a single-row write plus exact validated
        // readback can extend a previously validated snapshot without a full scan.
        if tx.total_changes().checked_sub(before) != Some(1)
            || read_step(&tx, step, &self.allowlist, &self.route)? != Some(record.clone())
        {
            return Err("unexpected switch journal mutation".into());
        }
        let changes = tx.total_changes();
        tx.commit().map_err(db)?;
        // Keep the version sampled UNDER the writer lock, not a post-commit
        // sample which could accidentally certify a different writer's commit.
        self.validated.replace(Some(Validated {
            version,
            changes,
            last: Some(record.clone()),
        }));
        Ok(record)
    }

    /// Offline replay never calls a loader, inference adapter or wall clock.
    pub fn replay(&self) -> Result<Vec<SwitchRecord>> {
        let tx = self.conn.unchecked_transaction().map_err(db)?;
        let records = read_records(&tx, &self.allowlist, &self.route)?;
        tx.commit().map_err(db)?;
        Ok(records)
    }

    /// Mock inference consumes committed selection. No cached mutable weight
    /// state can disagree with a second opener or a failed journal transaction.
    pub fn infer(&self, prompt: &str) -> Result<MockInference> {
        let tx = self.conn.unchecked_transaction().map_err(db)?;
        let (_, last) = validated_tail(&tx, &self.validated, &self.allowlist, &self.route)?;
        tx.commit().map_err(db)?;
        Ok(MockInference {
            base_model: self.route.base_model.clone(),
            adapter_sha: last.as_ref().filter(|r| !r.fallback).map(|r| r.adapter_sha),
            prompt: prompt.into(),
        })
    }
}

fn read_records(
    conn: &Connection,
    allowlist: &Allowlist,
    route: &MockRoute,
) -> Result<Vec<SwitchRecord>> {
    let mut stmt = conn.prepare(
        "SELECT step_id,adapter_id,adapter_sha,latency_ms,fallback FROM adapter_switches ORDER BY step_id",
    ).map_err(db)?;
    let mut rows = stmt.query([]).map_err(db)?;
    let mut records = Vec::new();
    while let Some(row) = rows.next().map_err(db)? {
        records.push(decode_record(row, allowlist, route)?);
    }
    Ok(records)
}

fn read_step(
    conn: &Connection,
    step: i64,
    allowlist: &Allowlist,
    route: &MockRoute,
) -> Result<Option<SwitchRecord>> {
    let mut stmt = conn.prepare(
        "SELECT step_id,adapter_id,adapter_sha,latency_ms,fallback FROM adapter_switches WHERE step_id=?",
    ).map_err(db)?;
    let mut rows = stmt.query([step]).map_err(db)?;
    rows.next()
        .map_err(db)?
        .map(|r| decode_record(r, allowlist, route))
        .transpose()
}

fn decode_record(
    row: &rusqlite::Row<'_>,
    allowlist: &Allowlist,
    route: &MockRoute,
) -> Result<SwitchRecord> {
    #[cfg(test)]
    HISTORY_ROWS.with(|n| n.set(n.get() + 1));
    let step_id =
        u64::try_from(row.get::<_, i64>(0).map_err(db)?).map_err(|_| "invalid recorded step id")?;
    let adapter_id: String = row.get(1).map_err(db)?;
    let hash: Vec<u8> = row.get(2).map_err(db)?;
    let latency_ms: u32 = row.get(3).map_err(db)?;
    let fallback: i64 = row.get(4).map_err(db)?;
    let adapter_sha: [u8; 32] = hash
        .try_into()
        .map_err(|_| "invalid recorded adapter hash")?;
    if allowlist.0.get(&adapter_id) != Some(&adapter_sha)
        || fallback != i64::from(!route.hot_swap)
        || latency_ms
            != if route.hot_swap {
                route.switch_latency_ms
            } else {
                0
            }
    {
        return Err("invalid adapter switch recording".into());
    }
    Ok(SwitchRecord {
        step_id,
        adapter_id,
        adapter_sha,
        latency_ms,
        fallback: fallback == 1,
    })
}

#[cfg(test)]
thread_local! { static HISTORY_ROWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod history_work {
    use super::*;
    fn session(hot_swap: bool) -> MockSession {
        MockSession::open(
            ":memory:",
            Allowlist(BTreeMap::from([("math".into(), [1; 32])])),
            MockRoute {
                base_model: "base".into(),
                hot_swap,
                switch_latency_ms: 7,
            },
        )
        .unwrap()
    }
    #[test]
    fn repeated_switch_history_work_is_bounded() {
        for hot_swap in [true, false] {
            let mut s = session(hot_swap);
            for step in 0..512 {
                s.switch_adapter(&["lora.switch:math"], step, "math")
                    .unwrap();
            }
            HISTORY_ROWS.with(|n| n.set(0));
            for step in 512..544 {
                s.switch_adapter(&["lora.switch:math"], step, "math")
                    .unwrap();
            }
            let append = HISTORY_ROWS.with(|n| n.replace(0));
            for _ in 0..32 {
                s.switch_adapter(&["lora.switch:math"], 100, "math")
                    .unwrap();
            }
            let retry = HISTORY_ROWS.with(|n| n.replace(0));
            println!("hot_swap={hot_swap} retained=512 append32={append} retry32={retry}");
            assert_eq!(append, 32);
            assert_eq!(retry, 32);
            // Explicit replay is still full even when the cache is warm.
            assert_eq!(s.replay().unwrap().len(), 544);
            assert_eq!(HISTORY_ROWS.with(|n| n.replace(0)), 544);
        }
    }
    #[test]
    fn infer_history_work_is_bounded() {
        for hot_swap in [true, false] {
            let mut s = session(hot_swap);
            for step in 0..544 {
                s.switch_adapter(&["lora.switch:math"], step, "math")
                    .unwrap();
            }
            HISTORY_ROWS.with(|n| n.set(0));
            for _ in 0..32 {
                assert_eq!(
                    s.infer("p").unwrap().adapter_sha,
                    hot_swap.then_some([1; 32])
                );
            }
            let infer = HISTORY_ROWS.with(|n| n.replace(0));
            println!("hot_swap={hot_swap} retained=544 infer32={infer}");
            assert_eq!(infer, 0);
        }
    }
}
