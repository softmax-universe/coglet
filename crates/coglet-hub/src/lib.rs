//! Fixed hand-edited hub kernel. No product code or guest-controlled policy.
pub use coglet_common::hash;
pub use coglet_common::sqlite;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub mod browser_health;
// Keep existing embedding clients source-compatible; implementations live in browser/.
#[cfg(all(unix, feature = "browser-installed-host"))]
pub use browser::process as browser_process;
#[cfg(all(unix, feature = "browser-provider-native"))]
pub use browser::supervisor as browser_supervisor;
#[cfg(all(unix, feature = "private-ownership-foundation"))]
pub use browser::{
    installed_owner as browser_installed_owner, installed_router as browser_installed_router,
};
pub mod app_presence;
pub mod browser;
pub mod build;
pub mod cogent_router;
pub mod face_presence;
#[cfg(feature = "optimizer-operator")]
pub mod gate;
pub mod gateway_worker;
#[cfg(all(unix, feature = "installed-work-host"))]
pub mod installed_work;
#[cfg(all(feature = "qualification-test-support", not(debug_assertions)))]
compile_error!("qualification-test-support is forbidden in release builds");
// The Chrome coglets run in coglet-graph, which checkpoints its journals, and the
// runtime refuses checkpoints while private ownership is on.
#[cfg(all(feature = "chrome-coglets", feature = "private-ownership-foundation"))]
compile_error!("chrome-coglets cannot be combined with private-ownership-foundation");

mod intent_contract;
pub mod kernel;
pub mod mail_routing;
pub mod mcp_gateway;
pub mod memory_boundary;
pub mod operator;
pub mod peering;
pub mod peering_service;
pub mod presence;
pub mod private_rows;
#[cfg(unix)]
pub mod proxy;
pub mod realtime;
#[cfg(unix)]
pub mod rpc_proxy;
pub mod runtime_entry;
#[cfg(all(test, unix))]
mod scoped_memory;
pub mod serve_tail;
pub mod session_inbox;
#[cfg(unix)]
pub mod spawn_provisioner;
#[cfg(test)]
mod store_startup_tests;
pub mod work_router;
pub mod work_service;
pub use kernel::{ActionGrant, EventGrant, Kernel, Registration};
pub use mail_routing::HubWorkerCapability;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("conflict (expected offset {0})")]
    Conflict(u64),
    #[error("invalid_argument")]
    Invalid,
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("deadline_exceeded")]
    DeadlineExceeded,
    #[error("unavailable")]
    Unavailable,
    #[error("unavailable")]
    WorkReceiverBusy,
    #[error("unsupported_version")]
    UnsupportedVersion,
    #[error("resource_exhausted")]
    Full,
    #[error("permission_denied")]
    Denied,
    #[error("split authority.db state requires explicit offline migration")]
    SplitAuthority,
    #[error("{0}")]
    Authority(#[from] coglet_proto::authority::AuthorityError),
    #[error("storage unavailable")]
    Storage(#[from] rusqlite::Error),
    #[error("invalid stored encoding")]
    Encoding(#[from] serde_json::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
pub struct Store {
    db: Connection,
}

/// Legacy trusted-local snapshot/ack APIs never expose or consume private payloads
/// when the ownership foundation is compiled in (ADR-0038 fence boundary).
#[cfg(feature = "private-ownership-foundation")]
const LEGACY_PUBLIC: &str = " AND private_source IS NULL";
#[cfg(not(feature = "private-ownership-foundation"))]
const LEGACY_PUBLIC: &str = "";

fn number(s: String) -> Result<u64> {
    s.parse().map_err(|_| Error::Invalid)
}
fn audit(tx: &Transaction<'_>, record: Value) -> Result<()> {
    if tx.execute(
        "INSERT INTO audit(record) VALUES(?1)",
        [serde_json::to_string(&record)?],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}
impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut db = Connection::open(path.as_ref())?;
        crate::sqlite::busy_timeout(&db, Duration::from_secs(5))?;
        // Do not let a feature-disabled build interpret ownership-era rows as
        // legacy public deliveries. Downgrade is not an ownership reset.
        #[cfg(not(feature = "private-ownership-foundation"))]
        {
            let ownership_store: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='private_policy')",
                [], |r| r.get(0),
            )?;
            if ownership_store {
                return Err(Error::UnsupportedVersion);
            }
        }
        crate::sqlite::wal_full(&db)?;
        let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        // SQLite may return the old mode without an error (e.g. a failed
        // journal-mode transition). A file-backed Store must never escape with
        // weaker durability; explicit in-memory fixtures cannot use WAL.
        if mode != "wal" && path.as_ref() != Path::new(":memory:") {
            return Err(Error::Unavailable);
        }
        // Keep FULL durability, but pay for one schema commit rather than one
        // commit/fsync per DDL statement. An initializer failure rolls back the
        // entire schema/seed/migration set before this connection can escape.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Recheck after writer acquisition: a concurrent feature-enabled opener
        // may have committed between the read-only downgrade check and BEGIN.
        #[cfg(not(feature = "private-ownership-foundation"))]
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='private_policy')",
            [], |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::UnsupportedVersion);
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS cursors(peer TEXT, target TEXT, next TEXT NOT NULL, PRIMARY KEY(peer,target));
          CREATE TABLE IF NOT EXISTS batches(peer TEXT, target TEXT, offset TEXT, input BLOB NOT NULL, next TEXT NOT NULL, PRIMARY KEY(peer,target,offset));
          CREATE TABLE IF NOT EXISTS watermarks(target TEXT, source TEXT, seq TEXT NOT NULL, PRIMARY KEY(target,source));
          CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, target TEXT NOT NULL, event TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS outcomes(target TEXT, action_id TEXT, event TEXT NOT NULL, PRIMARY KEY(target,action_id));
          CREATE TABLE IF NOT EXISTS actions(target TEXT, id TEXT, peer TEXT NOT NULL, request TEXT NOT NULL, PRIMARY KEY(target,id));
          CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY, record TEXT NOT NULL);
          CREATE TRIGGER IF NOT EXISTS audit_no_update BEFORE UPDATE ON audit BEGIN SELECT RAISE(ABORT,'append only'); END;
          CREATE TRIGGER IF NOT EXISTS audit_no_delete BEFORE DELETE ON audit BEGIN SELECT RAISE(ABORT,'append only'); END;")?;
        kernel::promotion::initialize(&tx)?;
        operator::initialize(&tx)?;
        #[cfg(unix)]
        kernel::saga::initialize(&tx)?;
        build::initialize(&tx)?;
        memory_boundary::initialize(&tx)?;
        presence::initialize(&tx)?;
        peering::initialize(&tx)?;
        work_router::initialize(&tx)?;
        work_router::browser_poll::initialize(&tx)?;
        #[cfg(feature = "private-ownership-foundation")]
        kernel::private_ownership::initialize(&tx)?;
        mail_routing::initialize(&tx)?;
        cogent_router::initialize(&tx)?;
        tx.commit()?;
        Ok(Self { db })
    }
    /// Caller authorizes the authenticated relay binding before this atomic admission.
    /// Event bytes use the same deterministic profile as the transport, not JSON ordering.
    pub fn admit_events(
        &mut self,
        peer: &str,
        target: &str,
        offset: u64,
        events: &[Value],
    ) -> Result<u64> {
        self.admit_events_with_targets(peer, target, offset, events, None, false)
            .map(|(next, _)| next)
    }

    pub(crate) fn admit_events_with_targets(
        &mut self,
        peer: &str,
        target: &str,
        offset: u64,
        events: &[Value],
        trusted_unix: Option<u64>,
        require_live_authority: bool,
    ) -> Result<(u64, Vec<String>)> {
        if events.len() > 64 {
            return Err(Error::Invalid);
        }
        let encoded = coglet_proto::wire::encode(&json!(events)).map_err(|_| Error::Invalid)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expected = tx
            .query_row(
                "SELECT next FROM cursors WHERE peer=?1 AND target=?2",
                params![peer, target],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(number)
            .transpose()?
            .unwrap_or(0);
        if !events.is_empty() {
            let old = tx
                .query_row(
                    "SELECT input,next FROM batches WHERE peer=?1 AND target=?2 AND offset=?3",
                    params![peer, target, offset.to_string()],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            if let Some((input, next)) = old {
                #[cfg(feature = "private-ownership-foundation")]
                let same = input == encoded
                    || kernel::private_ownership::tombstone_matches(&input, &encoded);
                #[cfg(not(feature = "private-ownership-foundation"))]
                let same = input == encoded;
                return if same {
                    Ok((number(next)?, Vec::new()))
                } else {
                    Err(Error::Conflict(expected))
                };
            }
        }
        if offset != expected {
            return Err(Error::Conflict(expected));
        }
        if events.is_empty() {
            return Ok((expected, Vec::new()));
        }
        let next = offset.checked_add(events.len() as u64).ok_or(Error::Full)?;
        let compiled_route = mail_routing::load_compiled_table(&tx, target)?;
        let mut delivered_targets = Vec::with_capacity(events.len());
        for event in events {
            if event["kind"] == "action.outcome" {
                let action_id = event["payload"]["id"].as_str().ok_or(Error::Invalid)?;
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outcomes WHERE target=?1 AND action_id=?2)",
                    params![target, action_id],
                    |r| r.get(0),
                )?;
                if exists {
                    return Err(Error::Conflict(expected));
                }
                tx.execute(
                    "INSERT INTO outcomes VALUES(?1,?2,?3)",
                    params![target, action_id, serde_json::to_string(event)?],
                )?;
            }
            #[cfg(feature = "private-ownership-foundation")]
            let private = Store::private_admission(&tx, target, event)?;
            let source = event["source"].as_str().ok_or(Error::Invalid)?;
            let seq = event["seq"].as_u64().ok_or(Error::Invalid)?;
            let watermark = tx
                .query_row(
                    "SELECT seq FROM watermarks WHERE target=?1 AND source=?2",
                    params![target, source],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .map(number)
                .transpose()?;
            if watermark.is_some_and(|old| seq <= old) {
                return Err(Error::Conflict(expected));
            }
            tx.execute("INSERT INTO watermarks VALUES(?1,?2,?3) ON CONFLICT(target,source) DO UPDATE SET seq=excluded.seq", params![target,source,seq.to_string()])?;
            #[cfg(feature = "private-ownership-foundation")]
            let is_private_overlay = private.is_some();
            #[cfg(not(feature = "private-ownership-foundation"))]
            let is_private_overlay = false;
            let deliver_target = mail_routing::resolve_delivery_target(
                &tx,
                &mail_routing::DeliveryContext {
                    supervisor_target: target,
                    compiled_table: compiled_route.as_ref(),
                    trusted_unix,
                    require_live_authority,
                    is_private_overlay,
                },
                event,
                seq,
            )?;
            // Charge capacity to the resolved destination, including fallback.
            // Any later refusal rolls back the entire batch and its watermarks.
            let pending: i64 = tx.query_row(
                "SELECT count(*) FROM events WHERE target=?1",
                [&deliver_target],
                |r| r.get(0),
            )?;
            if pending >= 256 {
                return Err(Error::Full);
            }
            tx.execute(
                "INSERT INTO events(target,event) VALUES(?1,?2)",
                params![deliver_target, serde_json::to_string(event)?],
            )?;
            delivered_targets.push(deliver_target);
            #[cfg(feature = "private-ownership-foundation")]
            if let Some((source, epoch)) = private {
                tx.execute(
                    "UPDATE events SET private_source=?1,private_epoch=?2 WHERE id=last_insert_rowid()",
                    params![source, epoch.to_string()],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO batches VALUES(?1,?2,?3,?4,?5)",
            params![peer, target, offset.to_string(), encoded, next.to_string()],
        )?;
        tx.execute("INSERT INTO cursors VALUES(?1,?2,?3) ON CONFLICT(peer,target) DO UPDATE SET next=excluded.next", params![peer,target,next.to_string()])?;
        audit(
            &tx,
            json!({"method":"hub.events","peer":peer,"target":target,"offset":offset,"next_offset":next,"outcome":"admitted"}),
        )?;
        tx.commit()?;
        Ok((next, delivered_targets))
    }
    /// Stable local delivery tokens; never reused after acknowledgement/restart.
    pub fn event_deliveries(&self, target: &str) -> Result<Vec<(i64, Value)>> {
        let mut q = self.db.prepare(&format!(
            "SELECT id,event FROM events WHERE target=?1{LEGACY_PUBLIC} ORDER BY id"
        ))?;
        q.query_map([target], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|row| {
            let (id, event) = row?;
            Ok((id, serde_json::from_str(&event)?))
        })
        .collect()
    }
    /// Local adapter calls only after its consumer durably commits processing.
    /// Batch receipts and source watermarks outlive payload consumption.
    pub fn ack_events(&mut self, target: &str, through: i64) -> Result<()> {
        if through < 1 {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count = tx.execute(
            &format!("DELETE FROM events WHERE target=?1 AND id<=?2{LEGACY_PUBLIC}"),
            params![target, through],
        )?;
        if count > 0 {
            audit(
                &tx,
                json!({"method":"kernel.events.ack","target":target,"through":through,"count":count,"outcome":"consumed"}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn pending_events(&self, target: &str) -> Result<Vec<Value>> {
        let mut q = self.db.prepare(&format!(
            "SELECT event FROM events WHERE target=?1{LEGACY_PUBLIC} ORDER BY id"
        ))?;
        q.query_map([target], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }
    /// Persist the once-mapped complete request before any network dispatch.
    pub fn retain_action(
        &mut self,
        peer: &str,
        target: &str,
        id: &str,
        request: &Value,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = tx
            .query_row(
                "SELECT peer,request FROM actions WHERE target=?1 AND id=?2",
                params![target, id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((old_peer, old)) = previous {
            return if old_peer == peer && serde_json::from_str::<Value>(&old)? == *request {
                Ok(())
            } else {
                Err(Error::Conflict(0))
            };
        }
        tx.execute(
            "INSERT INTO actions VALUES(?1,?2,?3,?4)",
            params![target, id, peer, serde_json::to_string(request)?],
        )?;
        audit(
            &tx,
            json!({"method":"hub.actions","target":target,"operation_id":request["correlation_id"],"action_id":id,"peer":peer,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn action(&self, target: &str, id: &str) -> Result<Option<(String, Value)>> {
        let row = self
            .db
            .query_row(
                "SELECT peer,request FROM actions WHERE target=?1 AND id=?2",
                params![target, id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(peer, request)| Ok((peer, serde_json::from_str(&request)?)))
            .transpose()
    }
    pub fn audit(&self) -> Result<Vec<Value>> {
        let mut q = self.db.prepare("SELECT record FROM audit ORDER BY id")?;
        q.query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect()
    }
}
