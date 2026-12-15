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
use std::{collections::BTreeMap, path::Path};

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
        };
        session.replay()?;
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
        let existing = read_records(&tx, &self.allowlist, &self.route)?;
        if let Some(old) = existing.iter().find(|r| r.step_id == step_id) {
            return if old == &record {
                Ok(old.clone())
            } else {
                Err("step conflict".into())
            };
        }
        if existing.last().is_some_and(|r| r.step_id >= step_id) {
            return Err("out-of-order step".into());
        }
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
        tx.commit().map_err(db)?;
        Ok(record)
    }

    /// Offline replay never calls a loader, inference adapter or wall clock.
    pub fn replay(&self) -> Result<Vec<SwitchRecord>> {
        read_records(&self.conn, &self.allowlist, &self.route)
    }

    /// Mock inference consumes committed selection. No cached mutable weight
    /// state can disagree with a second opener or a failed journal transaction.
    pub fn infer(&self, prompt: &str) -> Result<MockInference> {
        let records = self.replay()?;
        Ok(MockInference {
            base_model: self.route.base_model.clone(),
            adapter_sha: records
                .last()
                .filter(|r| !r.fallback)
                .map(|r| r.adapter_sha),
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
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, u32>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(db)?;
    let mut records = Vec::new();
    for row in rows {
        let (step_id, adapter_id, hash, latency_ms, fallback) = row.map_err(db)?;
        let step_id = u64::try_from(step_id).map_err(|_| "invalid recorded step id")?;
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
        records.push(SwitchRecord {
            step_id,
            adapter_id,
            adapter_sha,
            latency_ms,
            fallback: fallback == 1,
        });
    }
    Ok(records)
}
