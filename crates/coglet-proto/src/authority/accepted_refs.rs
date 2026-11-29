//! Read-only custody of retired signed artifacts and operation receipts.
//!
//! No admission, transfer, staging or activation API remains. Immutable legacy
//! SQL/WAL bytes are recovery evidence, never authority for a current patch.
use super::{Authority, AuthorityError, Scope, valid};
#[cfg(test)]
mod retention_tests;
use crate::git_metadata::VerifiedRef;
use crate::retired_method::RetiredMethod;
use iroh::EndpointId;
#[cfg(test)]
use rusqlite::Connection;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("conflict")]
    Conflict,
    #[error(transparent)]
    Authority(#[from] AuthorityError),
    #[error("accepted-ref storage unavailable or corrupt")]
    Storage,
}
impl From<rusqlite::Error> for StoreError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone)]
pub struct AcceptedRefStore {
    authority: Authority,
}
impl AcceptedRefStore {
    /// Bind to the *same* database/lock as authority, including :memory: stores.
    pub fn new(authority: Authority) -> Result<Self> {
        {
            let mut state = authority.0.lock().map_err(|_| StoreError::Storage)?;
            let tx = state
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS proto_ref_audit(
                id INTEGER PRIMARY KEY, hub TEXT NOT NULL, coglet TEXT NOT NULL,
                ref TEXT NOT NULL, mode TEXT NOT NULL, signed TEXT NOT NULL,
                peer TEXT NOT NULL, actor TEXT NOT NULL, ticket TEXT,
                grant_generation TEXT NOT NULL, delegation_generation TEXT,
                accepted_at TEXT NOT NULL, bundle BLOB NOT NULL);
                CREATE TABLE IF NOT EXISTS proto_accepted_refs(
                hub TEXT NOT NULL, coglet TEXT NOT NULL, ref TEXT NOT NULL,
                mode TEXT NOT NULL, signed TEXT NOT NULL, generation TEXT NOT NULL,
                tip TEXT NOT NULL, audit_id INTEGER NOT NULL REFERENCES proto_ref_audit(id),
                PRIMARY KEY(hub,coglet,ref));
                CREATE TABLE IF NOT EXISTS proto_git_operations(
                peer TEXT NOT NULL, operation_id TEXT NOT NULL, target TEXT NOT NULL,
                digest TEXT NOT NULL, receipt TEXT NOT NULL,
                audit_id INTEGER NOT NULL REFERENCES proto_ref_audit(id),
                PRIMARY KEY(peer,operation_id,target));
                CREATE TABLE IF NOT EXISTS proto_git_intents(
                peer TEXT NOT NULL, operation_id TEXT NOT NULL, target TEXT NOT NULL,
                request TEXT NOT NULL, PRIMARY KEY(peer,operation_id,target));
                CREATE TABLE IF NOT EXISTS proto_preinstall_boundaries(
                audit_id INTEGER PRIMARY KEY REFERENCES proto_ref_audit(id),
                peer TEXT NOT NULL, operation_id TEXT NOT NULL, target TEXT NOT NULL,
                completed_at TEXT NOT NULL);
                DROP TRIGGER IF EXISTS proto_git_terminal_immutable;
                CREATE TRIGGER proto_git_terminal_immutable
                BEFORE UPDATE ON proto_git_operations
                WHEN json_extract(OLD.receipt,'$.state') IS NOT 'queued'
                BEGIN SELECT RAISE(ABORT,'immutable terminal receipt'); END;
                CREATE TRIGGER IF NOT EXISTS proto_git_operation_no_delete
                BEFORE DELETE ON proto_git_operations
                BEGIN SELECT RAISE(ABORT,'retained operation'); END;
                CREATE TRIGGER IF NOT EXISTS proto_git_operation_no_replace
                BEFORE INSERT ON proto_git_operations WHEN EXISTS(
                    SELECT 1 FROM proto_git_operations WHERE peer=NEW.peer AND operation_id=NEW.operation_id AND target=NEW.target)
                BEGIN SELECT RAISE(ABORT,'retained operation'); END;
                DROP TRIGGER IF EXISTS proto_git_completion_only;
                CREATE TRIGGER proto_git_completion_only
                BEFORE UPDATE ON proto_git_operations WHEN
                    NEW.peer != OLD.peer OR NEW.operation_id != OLD.operation_id OR NEW.target != OLD.target
                    OR NEW.digest != OLD.digest OR NEW.audit_id != OLD.audit_id
                    OR json_extract(NEW.receipt,'$.operation_id') IS NOT OLD.operation_id
                    OR COALESCE(json_extract(NEW.receipt,'$.state'),'') NOT IN ('applied','failed','cancelled')
                BEGIN SELECT RAISE(ABORT,'completion only'); END;
                CREATE TRIGGER IF NOT EXISTS proto_git_intent_no_update BEFORE UPDATE ON proto_git_intents
                BEGIN SELECT RAISE(ABORT,'immutable intent'); END;
                CREATE TRIGGER IF NOT EXISTS proto_git_intent_no_delete BEFORE DELETE ON proto_git_intents
                BEGIN SELECT RAISE(ABORT,'retained intent'); END;
                CREATE TRIGGER IF NOT EXISTS proto_git_intent_no_replace BEFORE INSERT ON proto_git_intents
                WHEN EXISTS(SELECT 1 FROM proto_git_intents WHERE peer=NEW.peer AND operation_id=NEW.operation_id AND target=NEW.target)
                BEGIN SELECT RAISE(ABORT,'retained intent'); END;
                CREATE TRIGGER IF NOT EXISTS proto_preinstall_no_update BEFORE UPDATE ON proto_preinstall_boundaries
                BEGIN SELECT RAISE(ABORT,'immutable boundary'); END;
                CREATE TRIGGER IF NOT EXISTS proto_preinstall_no_delete BEFORE DELETE ON proto_preinstall_boundaries
                BEGIN SELECT RAISE(ABORT,'retained boundary'); END;
                CREATE TRIGGER IF NOT EXISTS proto_preinstall_no_replace BEFORE INSERT ON proto_preinstall_boundaries
                WHEN EXISTS(SELECT 1 FROM proto_preinstall_boundaries WHERE audit_id=NEW.audit_id)
                BEGIN SELECT RAISE(ABORT,'retained boundary'); END;",
            )?;
            tx.commit()?;
        }
        Ok(Self { authority })
    }

    /// Read-only startup fence, under the same SQL writer as install/patch.
    /// An unresolved retired mutation cannot be reinterpreted as manage authority
    /// or silently abandoned. Explicit historical recovery is required; this
    /// reader never completes it, creates a boundary or changes its original.
    /// Absent retired tables are legal; malformed present tables fail closed.
    pub fn require_settled(&self, peer: EndpointId, target: &str) -> Result<()> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let kind: Option<String> = tx
            .query_row(
                "SELECT type FROM sqlite_master WHERE name='proto_git_operations'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(kind) = kind {
            if kind != "table" {
                return Err(StoreError::Storage);
            }
            // CREATE TABLE IF NOT EXISTS cannot validate an existing ledger.
            // Reading terminal-shaped values from a truncated or unconstrained
            // table is not proof that original custody survived. Check the frozen
            // required columns/NOT NULL/compound primary key and audit linkage.
            let columns = tx
                .prepare("PRAGMA table_info(proto_git_operations)")?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, i32>(5)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let expected = [
                ("peer", "TEXT", true, 1),
                ("operation_id", "TEXT", true, 2),
                ("target", "TEXT", true, 3),
                ("digest", "TEXT", true, 0),
                ("receipt", "TEXT", true, 0),
                ("audit_id", "INTEGER", true, 0),
            ];
            if columns
                .iter()
                .map(|(n, t, nn, pk)| (n.as_str(), t.as_str(), *nn, *pk))
                .ne(expected)
            {
                return Err(StoreError::Storage);
            }
            let links = tx
                .prepare("PRAGMA foreign_key_list(proto_git_operations)")?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if links != [("proto_ref_audit".into(), "audit_id".into(), "id".into())] {
                return Err(StoreError::Storage);
            }
            let mut query = tx.prepare(
                "SELECT operation_id,receipt FROM proto_git_operations WHERE peer=?1 AND target=?2",
            )?;
            let rows = query.query_map(params![peer.to_string(), target], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, raw) = row?;
                let receipt: Value = serde_json::from_str(&raw).map_err(|_| StoreError::Storage)?;
                if receipt["operation_id"] != id
                    || !valid("hub-mutation-receipt", &receipt)
                    || !matches!(
                        receipt["state"].as_str(),
                        Some("applied" | "failed" | "cancelled")
                    )
                {
                    return Err(StoreError::Storage);
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Read-only lookup of an admitted archived code-push receipt bound to its
    /// original actor/ticket/target. A different scope, an unknown ID, an
    /// observation-mode row, an ended ticket or a caller whose current
    /// original-method scope/grant is expired, revoked or of another generation
    /// are all `None`: callers must not distinguish them. Conveys no authority.
    /// Missing trusted time is also `None`. BEGIN IMMEDIATE serializes this
    /// snapshot with other connections' commits. The clock is sampled after that
    /// custody and again before returning a receipt; it must not call Authority.
    pub fn push_receipt_for_scope(
        &self,
        peer: EndpointId,
        target: &str,
        operation_id: &str,
        scope: &Scope,
        grant_generation: u64,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<Option<Value>> {
        let mut state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(now) = trusted_clock() else {
            return Ok(None);
        };
        let live: Option<(String, String, String, String)> = tx.query_row(
            "SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?5 AND s.target=?4 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",
            params![peer.to_string(), scope.actor, scope.ticket.as_deref().unwrap_or_default(), target, RetiredMethod::CodePush.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ).optional()?;
        let Some((grant_expiry, scope_expiry)) = live
            .as_ref()
            .and_then(|(ge, _, se, _)| Some((ge.parse::<u64>().ok()?, se.parse::<u64>().ok()?)))
        else {
            return Ok(None);
        };
        if !live.is_some_and(|(ge, gg, se, sg)| {
            ge.parse::<u64>().is_ok_and(|e| now < e)
                && se.parse::<u64>().is_ok_and(|e| now < e)
                && gg.parse::<u64>() == Ok(grant_generation)
                && sg.parse::<u64>() == Ok(grant_generation)
        }) {
            return Ok(None);
        }
        let raw: Option<String> = tx.query_row(
            "SELECT o.receipt FROM proto_git_operations o JOIN proto_ref_audit a ON a.id=o.audit_id WHERE o.peer=?1 AND o.operation_id=?2 AND o.target=?3 AND a.mode='authoritative' AND a.actor=?4 AND a.ticket IS ?5",
            params![peer.to_string(), operation_id, target, scope.actor, scope.ticket],
            |r| r.get(0),
        ).optional()?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let receipt: Value = serde_json::from_str(&raw).map_err(|_| StoreError::Storage)?;
        if !valid("hub-mutation-receipt", &receipt) {
            return Err(StoreError::Storage);
        }
        let Some(fresh) = trusted_clock() else {
            return Ok(None);
        };
        if fresh < now || fresh >= grant_expiry || fresh >= scope_expiry {
            return Ok(None);
        }
        drop(tx);
        Ok(Some(receipt))
    }

    /// Exact installed authoritative artifact, including after a newer ref was
    /// staged. This local read conveys no current execution authority.
    pub fn installed_bundle(&self, metadata: &VerifiedRef) -> Result<Vec<u8>> {
        let state = self.authority.0.lock().map_err(|_| StoreError::Storage)?;
        let signed = serde_json::to_string(metadata.signed()).map_err(|_| StoreError::Storage)?;
        state.db.query_row(
            "SELECT bundle FROM proto_ref_audit WHERE signed=?1 AND mode='authoritative' ORDER BY id DESC LIMIT 1",
            [signed], |r| r.get(0),
        ).optional()?.ok_or(StoreError::Authority(AuthorityError::PermissionDenied))
    }
}
