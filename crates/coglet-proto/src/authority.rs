//! Durable enrollment and exact peer grants, shared by hub services.
//! Operator configuration only: none of these methods are wire RPCs. Restart
//! closes enrollment windows and invalidates outstanding (not consumed) invites.
//! Clone one authority across sessions; SQLite serializes separate connections.
use iroh::{EndpointId, SecretKey};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthorityError {
    #[error("unauthenticated")]
    Unauthenticated,
    #[error("permission_denied")]
    PermissionDenied,
    #[error("resource_exhausted")]
    ResourceExhausted,
    #[error("invalid_argument")]
    InvalidArgument,
    #[error("authority storage unavailable")]
    Storage,
}
impl From<rusqlite::Error> for AuthorityError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
type Result<T> = std::result::Result<T, AuthorityError>;
pub mod accepted_refs;
mod peering;
pub use peering::EnrollmentPin;
mod browser_boundary;
mod browser_poll;
pub use browser_poll::BROWSER_POLL_HOLD_SECS;
mod delegation;
pub mod dynamic_targets;
pub use dynamic_targets::{DynamicProvisionInput, DynamicTargetRecord, ProvisionStoreError};
mod operator;
mod renewal;
pub use renewal::{RetainedGrant, RetainedScope};
pub mod patches;
#[cfg(test)]
mod patches_tests;
mod runtime_boundary;
mod ticket_cleanup;
pub use operator::{LocalConfiguration, LocalInvite};
pub use runtime_boundary::RuntimeAuthorizationWindow;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grant {
    pub method: String,
    pub target: Option<String>,
    /// Trusted verifier Unix seconds. No usable clock means no authorization.
    pub expires: u64,
    pub generation: u64,
}

/// Provenance asserted by a trusted hub after authenticating its client. Ticket
/// absence is an exact scope, never a union of the actor's ticket capabilities.
#[derive(Clone, Debug)]
pub struct Scope {
    pub actor: String,
    pub ticket: Option<String>,
}
impl Scope {
    fn valid(&self) -> bool {
        valid("hub-context", &serde_json::json!({"actor":self.actor}))
            && self
                .ticket
                .as_ref()
                .is_none_or(|t| valid("correlation-id", &serde_json::json!(t)))
    }
}

struct State {
    db: Connection,
    window: Option<Instant>,
    operator_window: Option<String>,
    invites: HashMap<String, Instant>,
    rate_epoch: Instant,
    attempts: HashMap<EndpointId, u32>,
    total_attempts: u32,
}
/// Shared durable enrollment authority.
///
/// Default production builds do not expose deterministic provisioning:
#[cfg_attr(
    not(feature = "test-controls"),
    doc = r#"
```compile_fail,E0599
use coglet_proto::authority::Authority;
use std::time::Duration;
let a = Authority::open(":memory:").unwrap();
let peer = iroh::SecretKey::generate().public();
a.test_issue_invite(peer, &"11".repeat(32), Duration::from_secs(60), vec![]);
```
"#
)]
#[derive(Clone)]
pub struct Authority(Arc<Mutex<State>>, Arc<Mutex<()>>);

fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}
fn valid(rule: &str, value: &serde_json::Value) -> bool {
    crate::wire::profile(value).is_ok_and(|v| coglet_types::validate(rule, &v).is_ok())
}
#[cfg(test)]
#[test]
fn authority_schema_never_recognizes_retired_methods() {
    for method in ["manage.patch", "manage.tail_log", "hub.install"] {
        assert!(valid("hub-method", &serde_json::json!(method)));
    }
    for method in [
        crate::retired_method::RetiredMethod::CodePush.as_str(),
        "debug.write",
        "debug.read",
    ] {
        assert!(!valid("hub-method", &serde_json::json!(method)), "{method}");
    }
}

/// Unsigned provisioning uses the current schema, never the historical one.
/// Canonical names need no clock; aliases require explicit trusted time.
fn grant_method(method: &str, trusted_unix: Option<u64>) -> Result<&str> {
    if method == crate::rpc::METHOD {
        return Ok(method);
    }
    let method = crate::manage_names::canonical_method(method, trusted_unix)
        .map_err(|_| AuthorityError::PermissionDenied)?;
    let value = crate::wire::profile(&serde_json::json!(method))
        .map_err(|_| AuthorityError::InvalidArgument)?;
    coglet_types::validate("hub-method", &value).map_err(|_| AuthorityError::InvalidArgument)?;
    Ok(method)
}

fn canonical_grants(mut grants: Vec<Grant>, trusted_unix: Option<u64>) -> Result<Vec<Grant>> {
    for g in &mut grants {
        g.method = grant_method(&g.method, trusted_unix)?.to_owned();
        if !valid("hub-target", &serde_json::json!(g.target)) {
            return Err(AuthorityError::InvalidArgument);
        }
    }
    for (i, g) in grants.iter().enumerate() {
        if grants[..i]
            .iter()
            .any(|old| old.method == g.method && old.target == g.target)
        {
            return Err(AuthorityError::InvalidArgument);
        }
    }
    Ok(grants)
}
impl Authority {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut db = Connection::open(path)?;
        crate::sqlite::busy_timeout(&db, Duration::from_secs(5))?;
        crate::sqlite::wal_full(&db)?;
        db.execute_batch("
          CREATE TABLE IF NOT EXISTS proto_peers(peer TEXT PRIMARY KEY);
          CREATE TABLE IF NOT EXISTS proto_delegations(hub TEXT NOT NULL, coglet TEXT NOT NULL, purpose TEXT NOT NULL CHECK(purpose='delegation'), device TEXT NOT NULL, generation TEXT NOT NULL, signed TEXT NOT NULL, active INTEGER NOT NULL, PRIMARY KEY(hub,coglet,purpose));
          CREATE TABLE IF NOT EXISTS proto_invites(hash TEXT PRIMARY KEY, peer TEXT NOT NULL, grants TEXT NOT NULL, used INTEGER NOT NULL DEFAULT 0);
          CREATE TABLE IF NOT EXISTS proto_operator_windows(id TEXT PRIMARY KEY, duration_ms TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS proto_scopes(peer TEXT NOT NULL, actor TEXT NOT NULL, ticket TEXT NOT NULL, method TEXT NOT NULL, target TEXT NOT NULL, expires TEXT NOT NULL, generation TEXT NOT NULL, PRIMARY KEY(peer,actor,ticket,method,target));
          CREATE TABLE IF NOT EXISTS proto_ended_tickets(actor TEXT NOT NULL, ticket TEXT NOT NULL, PRIMARY KEY(actor,ticket));
          CREATE TABLE IF NOT EXISTS proto_grants(peer TEXT NOT NULL, method TEXT NOT NULL, target TEXT NOT NULL, expires TEXT NOT NULL, generation TEXT NOT NULL, PRIMARY KEY(peer,method,target));")?;
        patches::initialize(&mut db).map_err(|_| AuthorityError::Storage)?;
        dynamic_targets::initialize(&db)?;
        Self::initialize_browser_poll(&db)?;
        Ok(Self(
            Arc::new(Mutex::new(State {
                db,
                window: None,
                operator_window: None,
                invites: HashMap::new(),
                rate_epoch: Instant::now(),
                attempts: HashMap::new(),
                total_attempts: 0,
            })),
            Arc::new(Mutex::new(())),
        ))
    }
    /// Acquire before either Authority or a coordinator when an operation
    /// needs both. This orders receiver browser work against lifecycle calls.
    pub fn lock_runtime_order(&self) -> std::result::Result<std::sync::MutexGuard<'_, ()>, String> {
        self.1
            .lock()
            .map_err(|_| "authority storage unavailable".into())
    }

    /// Open an operator-controlled monotonic enrollment window. Default closed.
    pub fn open_window(&self, duration: Duration) -> Result<()> {
        let until = Instant::now()
            .checked_add(duration)
            .ok_or(AuthorityError::InvalidArgument)?;
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        state.window = Some(until);
        state.operator_window = None;
        state.invites.clear();
        Ok(())
    }
    pub fn close_window(&self) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        state.window = None;
        state.operator_window = None;
        state.invites.clear();
        Ok(())
    }
    /// Returns a 256-bit OS-random secret once. Only its SHA-256 is persisted.
    /// Do not log the returned value. Initial grants are exact, never wildcarded.
    pub fn issue_invite(
        &self,
        peer: EndpointId,
        ttl: Duration,
        grants: Vec<Grant>,
    ) -> Result<String> {
        self.issue_invite_at(peer, ttl, grants, None)
    }
    /// As issue_invite, with explicit trusted authority time for dated aliases.
    /// Persist only canonical grants, never an extra alias capability.
    pub fn issue_invite_at(
        &self,
        peer: EndpointId,
        ttl: Duration,
        grants: Vec<Grant>,
        trusted_unix: Option<u64>,
    ) -> Result<String> {
        // iroh's secret generator uses its cryptographic OS-seeded RNG.
        let secret = hex::encode(SecretKey::generate().to_bytes());
        self.store_invite(peer, &secret, ttl, grants, trusted_unix)?;
        Ok(secret)
    }
    /// Trusted LOCAL fixture provisioning, never a wire operation. The supplied
    /// secret must be 64 lowercase hex characters. Do not use in deployments.
    /// Validation, hashing, one-use binding and expiry are shared with production.
    #[cfg(feature = "test-controls")]
    pub fn test_issue_invite(
        &self,
        peer: EndpointId,
        secret: &str,
        ttl: Duration,
        grants: Vec<Grant>,
    ) -> Result<()> {
        if secret.len() != 64
            || !secret
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(AuthorityError::InvalidArgument);
        }
        self.store_invite(peer, secret, ttl, grants, None)
    }
    fn store_invite(
        &self,
        peer: EndpointId,
        secret: &str,
        ttl: Duration,
        grants: Vec<Grant>,
        trusted_unix: Option<u64>,
    ) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let now = Instant::now();
        if !state.window.is_some_and(|end| end > now) {
            return Err(AuthorityError::Unauthenticated);
        }
        let grants = canonical_grants(grants, trusted_unix)?;
        let expiry = now
            .checked_add(ttl)
            .filter(|end| *end > now)
            .ok_or(AuthorityError::InvalidArgument)?;
        let hash = digest(secret);
        let grants = serde_json::to_string(&grants).map_err(|_| AuthorityError::InvalidArgument)?;
        state.db.execute(
            "INSERT INTO proto_invites(hash,peer,grants) VALUES(?1,?2,?3)",
            params![hash, peer.to_string(), grants],
        )?;
        state.invites.retain(|_, end| *end > now);
        state.invites.insert(hash, expiry);
        Ok(())
    }
    /// One transaction consumes the invite, enrolls the authenticated peer and
    /// installs all initial grants. Null invite recovers a lost success only.
    pub fn enroll(&self, peer: EndpointId, secret: Option<&str>) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let now = Instant::now();
        if now.duration_since(state.rate_epoch) >= Duration::from_secs(60) {
            state.rate_epoch = now;
            state.attempts.clear();
            state.total_attempts = 0;
        }
        if state.total_attempts >= 256 || state.attempts.get(&peer).copied().unwrap_or(0) >= 8 {
            return Err(AuthorityError::ResourceExhausted);
        }
        state.total_attempts += 1;
        *state.attempts.entry(peer).or_default() += 1;
        let hash = secret.map(digest);
        if let Some(hash) = &hash
            && (!state.window.is_some_and(|end| end > now)
                || !state.invites.get(hash).is_some_and(|end| *end > now))
        {
            return Err(AuthorityError::Unauthenticated);
        }
        let valid_until = hash.as_ref().and_then(|hash| {
            state
                .invites
                .get(hash)
                .copied()
                .zip(state.window)
                .map(|(invite, window)| invite.min(window))
        });
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if hash.is_some() && !valid_until.is_some_and(|end| end > Instant::now()) {
            return Err(AuthorityError::Unauthenticated);
        }
        if let Some(hash) = hash {
            let serialized: Option<String> = tx
                .query_row(
                    "SELECT grants FROM proto_invites WHERE hash=?1 AND peer=?2 AND used=0",
                    params![hash, peer.to_string()],
                    |r| r.get(0),
                )
                .optional()?;
            let serialized = serialized.ok_or(AuthorityError::Unauthenticated)?;
            let grants: Vec<Grant> =
                serde_json::from_str(&serialized).map_err(|_| AuthorityError::Storage)?;
            // A new invite cannot expand a previously enrolled identity.
            let existing: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
                [peer.to_string()],
                |r| r.get(0),
            )?;
            if existing {
                return Err(AuthorityError::Unauthenticated);
            }
            tx.execute(
                "INSERT INTO proto_peers(peer) VALUES(?1)",
                [peer.to_string()],
            )?;
            for g in grants {
                tx.execute("INSERT INTO proto_grants(peer,method,target,expires,generation) VALUES(?1,?2,?3,?4,?5)", params![peer.to_string(),g.method,g.target.unwrap_or_default(),g.expires.to_string(),g.generation.to_string()])?;
            }
            tx.execute("UPDATE proto_invites SET used=1 WHERE hash=?1", [hash])?;
        } else {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
                [peer.to_string()],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AuthorityError::Unauthenticated);
            }
        }
        if valid_until.is_some_and(|end| end <= Instant::now()) {
            return Err(AuthorityError::Unauthenticated);
        }
        tx.commit()?;
        Ok(())
    }
    /// Call again at every disclosure/chunk/application boundary. This is one
    /// intersection layer, NOT a substitute for policy, delegation or local grants.
    pub fn authorize(
        &self,
        peer: EndpointId,
        method: &str,
        target: Option<&str>,
        trusted_unix: Option<u64>,
        generation: u64,
    ) -> Result<()> {
        let now = trusted_unix.ok_or(AuthorityError::PermissionDenied)?;
        let method =
            grant_method(method, Some(now)).map_err(|_| AuthorityError::PermissionDenied)?;
        if !valid("hub-target", &serde_json::json!(target)) {
            return Err(AuthorityError::PermissionDenied);
        }
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let grant: Option<(String,String)> = state.db.query_row("SELECT g.expires,g.generation FROM proto_grants g JOIN proto_peers p ON p.peer=g.peer WHERE g.peer=?1 AND g.method=?2 AND g.target=?3", params![peer.to_string(),method,target.unwrap_or_default()], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        match grant {
            Some((expiry, gen_text))
                if expiry.parse::<u64>().is_ok_and(|e| now < e)
                    && gen_text.parse::<u64>() == Ok(generation) =>
            {
                Ok(())
            }
            _ => Err(AuthorityError::PermissionDenied),
        }
    }
    /// Provision exact local provenance authority. It cannot expand the peer's
    /// enrollment authority, which is independently intersected on every check.
    pub fn provision_scope(&self, peer: EndpointId, scope: &Scope, grant: &Grant) -> Result<()> {
        self.provision_scope_at(peer, scope, grant, None)
    }
    /// Local provisioning with a trusted sample for alias spelling. Peer grant,
    /// actor/ticket scope, expiry and generation remain independent constraints.
    pub fn provision_scope_at(
        &self,
        peer: EndpointId,
        scope: &Scope,
        grant: &Grant,
        trusted_unix: Option<u64>,
    ) -> Result<()> {
        let method = grant_method(&grant.method, trusted_unix)?;
        if !scope.valid() || !valid("hub-target", &serde_json::json!(grant.target)) {
            return Err(AuthorityError::InvalidArgument);
        }
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ended: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_ended_tickets WHERE actor=?1 AND ticket=?2)",
            params![scope.actor, scope.ticket.as_deref().unwrap_or_default()],
            |r| r.get(0),
        )?;
        if ended {
            return Err(AuthorityError::PermissionDenied);
        }
        // Insert-only operator provisioning; replacement requires an explicit
        // revocation/reprovisioning API (not a same-generation overwrite).
        tx.execute("INSERT INTO proto_scopes(peer,actor,ticket,method,target,expires,generation) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![peer.to_string(),scope.actor,scope.ticket.as_deref().unwrap_or_default(),method,grant.target.as_deref().unwrap_or_default(),grant.expires.to_string(),grant.generation.to_string()])?;
        tx.commit()?;
        Ok(())
    }
    /// One SQLite snapshot intersects enrollment, exact context and ticket state.
    /// The caller still intersects delegation, policy and method/path/ref limits.
    pub fn authorize_scope(
        &self,
        peer: EndpointId,
        scope: &Scope,
        grant: &Grant,
        trusted_unix: Option<u64>,
    ) -> Result<()> {
        let now = trusted_unix.ok_or(AuthorityError::PermissionDenied)?;
        let method =
            grant_method(&grant.method, Some(now)).map_err(|_| AuthorityError::PermissionDenied)?;
        if !scope.valid() || !valid("hub-target", &serde_json::json!(grant.target)) {
            return Err(AuthorityError::PermissionDenied);
        }
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let row: Option<(String,String,String,String)> = state.db.query_row("SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?4 AND s.target=?5 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)", params![peer.to_string(),scope.actor,scope.ticket.as_deref().unwrap_or_default(),method,grant.target.as_deref().unwrap_or_default()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        if row.is_some_and(|(ge, gg, se, sg)| {
            ge.parse::<u64>().is_ok_and(|e| now < e)
                && se.parse::<u64>().is_ok_and(|e| now < e)
                && gg.parse::<u64>() == Ok(grant.generation)
                && sg.parse::<u64>() == Ok(grant.generation)
        }) {
            Ok(())
        } else {
            Err(AuthorityError::PermissionDenied)
        }
    }
    /// Durable end marker prevents recreation of a completed ticket. Service
    /// owners must also cancel unapplied writes belonging to this exact scope.
    pub fn end_ticket(&self, scope: &Scope) -> Result<()> {
        if !scope.valid() || scope.ticket.is_none() {
            return Err(AuthorityError::InvalidArgument);
        }
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO proto_ended_tickets(actor,ticket) VALUES(?1,?2)",
            params![scope.actor, scope.ticket],
        )?;
        tx.execute(
            "DELETE FROM proto_scopes WHERE actor=?1 AND ticket=?2",
            params![scope.actor, scope.ticket],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// True when `peer` currently exists in `proto_peers`.
    pub fn is_enrolled(&self, peer: EndpointId) -> Result<bool> {
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let exists: bool = state.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
            [peer.to_string()],
            |r| r.get(0),
        )?;
        Ok(exists)
    }

    /// Existing sessions are not a cached capability: their next check fails.
    pub fn revoke_peer(&self, peer: EndpointId) -> Result<()> {
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::revoke_peer_in(&tx, peer)?;
        tx.commit()?;
        Ok(())
    }
    /// Shared-store owners may combine private-result retirement with peer
    /// revocation in one transaction, under configure_local's Authority guard.
    pub fn revoke_peer_in(tx: &rusqlite::Transaction<'_>, peer: EndpointId) -> Result<()> {
        tx.execute("DELETE FROM proto_peers WHERE peer=?1", [peer.to_string()])?;
        tx.execute("DELETE FROM proto_grants WHERE peer=?1", [peer.to_string()])?;
        tx.execute("DELETE FROM proto_scopes WHERE peer=?1", [peer.to_string()])?;
        tx.execute(
            "UPDATE proto_delegations SET active=0 WHERE device=?1",
            [peer.to_string()],
        )?;
        // Revocation also fences every outstanding invite for that identity.
        tx.execute(
            "UPDATE proto_invites SET used=1 WHERE peer=?1",
            [peer.to_string()],
        )?;
        Ok(())
    }
}
