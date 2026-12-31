//! Peer-scoped device registry, operator peer policies, and ALPN proxy authorization.
use super::*;
use rusqlite::{Connection, Transaction, TransactionBehavior};

fn is_ascii_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn same_node_id(expected: &str, actual: &str) -> bool {
    expected == actual
        || (is_ascii_uuid(expected)
            && is_ascii_uuid(actual)
            && expected.eq_ignore_ascii_case(actual))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizedPeer {
    pub node_id: String,
    pub role: String,
    pub name: String,
}

pub(super) fn failure(id: Value, error: Error) -> Value {
    let code = match &error {
        Error::Conflict(_) => "conflict",
        Error::Invalid => "invalid_argument",
        Error::Unauthenticated => "unauthenticated",
        Error::DeadlineExceeded => "deadline_exceeded",
        Error::Unavailable => "unavailable",
        Error::UnsupportedVersion => "unsupported_version",
        Error::Full => "resource_exhausted",
        Error::Denied => "permission_denied",
        Error::Authority(e) => match e {
            AuthorityError::Unauthenticated => "unauthenticated",
            AuthorityError::PermissionDenied => "permission_denied",
            AuthorityError::ResourceExhausted => "resource_exhausted",
            AuthorityError::InvalidArgument => "invalid_argument",
            AuthorityError::Storage => "unavailable",
        },
        _ => "unavailable",
    };
    let details = if let Error::Conflict(expected) = error {
        json!({"expected_offset":expected})
    } else {
        json!({})
    };
    json!({"type":"error","correlation_id":id,"error":{"code":code,"message":code,"retryable":matches!(code,"unavailable"|"resource_exhausted"),"details":details}})
}

pub(crate) fn connection_grant(method: &str) -> Option<(&'static str, &'static str)> {
    match method {
        "hub.health" => Some(("health_grants", "health")),
        "device.register" => Some(("device_grants", "device")),
        coglet_proto::realtime::METHOD => Some(("realtime_grants", "realtime")),
        coglet_proto::rpc::METHOD => Some(("rpc_grants", "rpc")),
        _ => None,
    }
}

pub(crate) fn load_revoked(db: &Connection) -> Result<DispatchFence> {
    let mut fence = DispatchFence::default();
    let mut stmt = db.prepare("SELECT peer FROM revoked_peers")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    for row in rows {
        if let Ok(peer) = row?.parse() {
            fence.revoked.insert(peer);
        }
    }
    Ok(fence)
}

pub(crate) fn revoke_in(tx: &Transaction<'_>, peer: EndpointId) -> Result<()> {
    let peer_str = peer.to_string();
    tx.execute("DELETE FROM devices WHERE peer=?1", params![&peer_str])?;
    tx.execute(
        "DELETE FROM device_grants WHERE peer=?1",
        params![&peer_str],
    )?;
    tx.execute("DELETE FROM rpc_grants WHERE peer=?1", params![&peer_str])?;
    tx.execute(
        "INSERT OR IGNORE INTO revoked_peers(peer) VALUES(?1)",
        params![&peer_str],
    )?;
    Ok(())
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS paired_policy_pins(peer TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS devices(
            peer TEXT PRIMARY KEY,
            node_id TEXT NOT NULL,
            role TEXT NOT NULL,
            name TEXT NOT NULL,
            capabilities TEXT NOT NULL,
            metadata TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS peer_policies(
            peer TEXT PRIMARY KEY,
            allowed_role TEXT,
            node_id TEXT,
            browser_allowed INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS revoked_peers(
            peer TEXT PRIMARY KEY
        );
        CREATE TABLE IF NOT EXISTS device_grants(
            peer TEXT PRIMARY KEY,
            generation TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS rpc_grants(
            peer TEXT PRIMARY KEY,
            generation TEXT NOT NULL
        );",
    )?;
    #[cfg(unix)]
    super::operator::paired::initialize(db)?;
    Ok(())
}

fn sync_connection_grants(tx: &Transaction<'_>, peer: EndpointId, grants: &[Grant]) -> Result<()> {
    for g in grants {
        if g.target.is_none()
            && let Some((table, name)) = connection_grant(&g.method)
        {
            tx.execute(
                &format!(
                    "INSERT INTO {table}(peer,generation) VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET generation=excluded.generation"
                ),
                params![peer.to_string(), g.generation.to_string()],
            )?;
            audit(
                tx,
                json!({"method":format!("operator.{name}_grant"),"peer":peer.to_string(),"generation":g.generation,"outcome":"configured"}),
            )?;
        }
        if g.method.starts_with("presence.") && g.target.is_none() {
            tx.execute(
                "INSERT OR REPLACE INTO presence_peer_grants(peer, method, generation) VALUES(?1,?2,?3)",
                params![peer.to_string(), g.method, g.generation.to_string()],
            )?;
        }
    }
    Ok(())
}

impl State {
    pub(super) fn register_device(&mut self, peer: EndpointId, request: &Value) -> Result<Value> {
        let generation: String = self
            .store
            .db
            .query_row(
                "SELECT generation FROM device_grants WHERE peer=?1",
                [peer.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        self.authority.authorize(
            peer,
            "device.register",
            None,
            (self.clock)(),
            generation.parse().map_err(|_| Error::Denied)?,
        )?;
        let params = &request["params"];
        let node_id = params["node_id"].as_str().ok_or(Error::Invalid)?;
        let role = params["role"].as_str().ok_or(Error::Invalid)?;
        let name = params["name"].as_str().ok_or(Error::Invalid)?;
        let capabilities = serde_json::to_string(&params["capabilities"])?;
        let metadata = serde_json::to_string(&params["metadata"])?;
        let policy: Option<(Option<String>, Option<String>)> = self
            .store
            .db
            .query_row(
                "SELECT allowed_role, node_id FROM peer_policies WHERE peer=?1",
                [peer.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((allowed_role, expected_node)) = policy {
            if let Some(allowed) = allowed_role
                && allowed != role
            {
                return Err(Error::Denied);
            }
            if let Some(expected) = expected_node
                && !same_node_id(&expected, node_id)
            {
                return Err(Error::Denied);
            }
        }
        let now = (self.clock)().unwrap_or(0) as i64;
        let tx = self.store.db.transaction()?;
        tx.execute(
            "INSERT INTO devices(peer, node_id, role, name, capabilities, metadata, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(peer) DO UPDATE SET
               node_id=excluded.node_id,
               role=excluded.role,
               name=excluded.name,
               capabilities=excluded.capabilities,
               metadata=excluded.metadata,
               updated_at=excluded.updated_at",
            params![
                peer.to_string(),
                node_id,
                role,
                name,
                capabilities,
                metadata,
                now
            ],
        )?;
        audit(
            &tx,
            json!({"method":"device.register","peer":peer.to_string(),"node_id":node_id,"role":role,"name":name}),
        )?;
        tx.commit()?;
        Ok(json!({"node_id": node_id, "role": role, "name": name}))
    }

    pub(super) fn resolve_peer_identity(&self, peer: EndpointId) -> Result<Option<AuthorizedPeer>> {
        let registered: Option<(String, String, String)> = self
            .store
            .db
            .query_row(
                "SELECT node_id, role, name FROM devices WHERE peer=?1",
                [peer.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let policy: Option<(Option<String>, Option<String>)> = self
            .store
            .db
            .query_row(
                "SELECT allowed_role, node_id FROM peer_policies WHERE peer=?1",
                [peer.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match (registered, policy) {
            (Some((node_id, role, name)), Some((allowed_role, expected_node))) => {
                if let Some(allowed) = allowed_role
                    && role != allowed
                {
                    return Err(Error::Denied);
                }
                if let Some(expected) = expected_node
                    && !same_node_id(&expected, &node_id)
                {
                    return Err(Error::Denied);
                }
                Ok(Some(AuthorizedPeer {
                    node_id,
                    role,
                    name,
                }))
            }
            (Some((node_id, role, name)), None) => Ok(Some(AuthorizedPeer {
                node_id,
                role,
                name,
            })),
            (None, Some((Some(allowed_role), Some(expected_node)))) => Ok(Some(AuthorizedPeer {
                name: expected_node.clone(),
                node_id: expected_node,
                role: allowed_role,
            })),
            (None, _) => Ok(None),
        }
    }
}

impl Kernel {
    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub async fn set_peer_policy(
        &self,
        peer: EndpointId,
        allowed_role: Option<String>,
        node_id: Option<String>,
        browser_allowed: bool,
    ) -> Result<()> {
        if let Some(role) = &allowed_role
            && !matches!(role.as_str(), "pod" | "client" | "hub")
        {
            return Err(Error::Invalid);
        }
        if let Some(node) = &node_id
            && !valid("device-node-id", &json!(node))
        {
            return Err(Error::Invalid);
        }
        let changed = self.changed.clone();
        self.work(move |s| {
            let tx = s
                .store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let pinned: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM paired_policy_pins WHERE peer=?1)",
                [peer.to_string()], |r| r.get(0),
            )?;
            if pinned {
                let current: (Option<String>, Option<String>, bool) = tx.query_row(
                    "SELECT allowed_role,node_id,browser_allowed FROM peer_policies WHERE peer=?1",
                    [peer.to_string()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
                )?;
                if current != (allowed_role.clone(), node_id.clone(), browser_allowed) {
                    return Err(Error::Conflict(0));
                }
            }
            tx.execute(
                "INSERT INTO peer_policies(peer, allowed_role, node_id, browser_allowed)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(peer) DO UPDATE SET
                   allowed_role=excluded.allowed_role,
                   node_id=excluded.node_id,
                   browser_allowed=excluded.browser_allowed",
                params![
                    peer.to_string(),
                    allowed_role,
                    node_id,
                    i64::from(browser_allowed)
                ],
            )?;
            audit(
                &tx,
                json!({"method":"operator.peer_policy","peer":peer.to_string(),"browser_allowed":browser_allowed}),
            )?;
            tx.commit()?;
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        })
        .await
    }

    /// Idempotently pre-enroll a peer and provision its grants unless the peer
    /// was explicitly revoked. Returns `Ok(true)` if pre-enrolled, `Ok(false)` if
    /// skipped due to prior revocation.
    pub async fn pre_enroll(&self, peer: EndpointId, grants: Vec<Grant>) -> Result<bool> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            let revoked: bool = s.store.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM revoked_peers WHERE peer=?1)",
                [peer.to_string()],
                |r| r.get(0),
            )?;
            if revoked || fence.revoked.contains(&peer) {
                return Ok(false);
            }
            s.authority.configure_local(|_| -> Result<()> {
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                Authority::pre_enroll_in(&tx, peer, &grants, (s.clock)())?;
                sync_connection_grants(&tx, peer, &grants)?;
                audit(
                    &tx,
                    json!({"method":"operator.pre_enroll","peer":peer.to_string(),"outcome":"enrolled"}),
                )?;
                tx.commit()?;
                Ok(())
            })?;
            Ok(true)
        })
        .await
    }

    /// Operator inverse of [`Kernel::revoke_peer`]: lift the revocation fence,
    /// enroll `peer` again and provision only `grants`. Nothing else that the
    /// revocation retired comes back. A peer that is neither revoked nor enrolled
    /// is refused, so this never replaces an invite. An enrolled peer must have
    /// exactly the requested grants already; only an idempotent retry is allowed.
    pub async fn allow_peer(&self, peer: EndpointId, grants: Vec<Grant>) -> Result<()> {
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            // Same lock order as revocation: State, boundary, Authority.
            let mut fence = boundary.lock().map_err(|_| Error::Denied)?;
            s.authority.configure_local(|_| -> Result<()> {
                let id = peer.to_string();
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let revoked = tx.execute("DELETE FROM revoked_peers WHERE peer=?1", [&id])? > 0;
                if !revoked
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
                        [&id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(Error::Denied);
                }
                // An enrolled peer is accepted only for an exact recovery retry.
                // pre_enroll_in is additive: accepting a narrower list would leave
                // unlisted authority (possibly outside this operator's ceilings).
                // Do not delete/recreate grants here: that would lose generation
                // and tombstone protections and retire attachments on a retry.
                if !revoked {
                    let mut stmt = tx.prepare(
                        "SELECT method,target,expires,generation FROM proto_grants WHERE peer=?1",
                    )?;
                    let existing = stmt
                        .query_map([&id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?, r.get::<_, String>(3)?))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    if existing.len() != grants.len()
                        || !existing.iter().all(|(method, target, expires, generation)| {
                            grants.iter().any(|g| {
                                g.method == *method
                                    && g.target.as_deref().unwrap_or_default() == target
                                    && g.expires.to_string() == *expires
                                    && g.generation.to_string() == *generation
                            })
                        })
                    {
                        return Err(Error::Denied);
                    }
                }
                // A replaced grant retires private attachments, as `grant.provision` does.
                for g in &grants {
                    let old: Option<(String, String)> = tx
                        .query_row(
                            "SELECT expires,generation FROM proto_grants WHERE peer=?1 AND method=?2 AND target=?3",
                            params![id, g.method, g.target.as_deref().unwrap_or_default()],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if old.is_some_and(|(expires, generation)| {
                        expires != g.expires.to_string() || generation != g.generation.to_string()
                    }) {
                        crate::operator::private::attach_purge_authority_in(
                            &tx,
                            &id,
                            g.target.as_deref(),
                            Some(&g.method),
                        )?;
                    }
                }
                Authority::pre_enroll_in(&tx, peer, &grants, (s.clock)())?;
                sync_connection_grants(&tx, peer, &grants)?;
                audit(
                    &tx,
                    json!({"method":"operator.allow_peer","peer":id,"outcome":"applied"}),
                )?;
                tx.commit()?;
                Ok(())
            })?;
            fence.revoked.remove(&peer);
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        })
        .await
    }

    /// Ensure grants on an already-enrolled peer at startup without re-issuing an
    /// invite. Returns `Ok(true)` if the peer is already enrolled (or revoked),
    /// `Ok(false)` if the peer is not yet enrolled and needs an invite.
    pub async fn sync_enrolled_peer_grants(
        &self,
        peer: EndpointId,
        grants: Vec<Grant>,
    ) -> Result<bool> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            if fence.revoked.contains(&peer) {
                return Ok(true);
            }
            if !s.authority.is_enrolled(peer)? {
                return Ok(false);
            }
            let now = (s.clock)();
            let active_grants: Vec<Grant> = grants
                .into_iter()
                .filter(|g| match (g.expires, now) {
                    (0, _) => true,
                    (exp, Some(now)) if exp <= now => {
                        eprintln!(
                            "ignoring expired startup grant method={} peer={}",
                            g.method, peer
                        );
                        false
                    }
                    _ => true,
                })
                .collect();
            if active_grants.is_empty() {
                return Ok(true);
            }
            s.authority.configure_local(|_| -> Result<()> {
                let tx = s
                    .store
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                for g in &active_grants {
                    Authority::configure_grant_in(&tx, peer, g, now)?;
                }
                sync_connection_grants(&tx, peer, &active_grants)?;
                tx.commit()?;
                Ok(())
            })?;
            Ok(true)
        })
        .await
    }

    pub fn is_peer_revoked(&self, peer: EndpointId) -> bool {
        self.boundary
            .lock()
            .map(|fence| fence.revoked.contains(&peer))
            .unwrap_or(true)
    }

    pub async fn is_peer_enrolled(&self, peer: EndpointId) -> Result<bool> {
        let boundary = self.boundary.clone();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            if fence.revoked.contains(&peer) {
                return Ok(false);
            }
            Ok(s.authority.is_enrolled(peer)?)
        })
        .await
    }

    pub async fn authorize_alpn_proxy(
        &self,
        peer: EndpointId,
        allowed_roles: &[String],
        require_browser_allowed: bool,
    ) -> Result<AuthorizedPeer> {
        let boundary = self.boundary.clone();
        let allowed_roles = allowed_roles.to_vec();
        self.work(move |s| {
            let fence = boundary.lock().map_err(|_| Error::Denied)?;
            if fence.revoked.contains(&peer) || !s.authority.is_enrolled(peer)? {
                return Err(Error::Denied);
            }
            let registered: Option<(String, String, String)> = s
                .store
                .db
                .query_row(
                    "SELECT node_id, role, name FROM devices WHERE peer=?1",
                    [peer.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let policy: Option<(Option<String>, Option<String>, i64)> = s
                .store
                .db
                .query_row(
                    "SELECT allowed_role, node_id, browser_allowed FROM peer_policies WHERE peer=?1",
                    [peer.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (node_id, role, name) = match (registered, &policy) {
                (Some((node_id, role, name)), Some((allowed_role, expected_node, _))) => {
                    if let Some(allowed) = allowed_role
                        && &role != allowed
                    {
                        return Err(Error::Denied);
                    }
                    if let Some(expected) = expected_node
                        && !same_node_id(expected, &node_id)
                    {
                        return Err(Error::Denied);
                    }
                    (node_id, role, name)
                }
                (Some(reg), None) => reg,
                (None, Some((Some(allowed_role), Some(expected_node), _))) => (
                    expected_node.clone(),
                    allowed_role.clone(),
                    expected_node.clone(),
                ),
                (None, _) => return Err(Error::Denied),
            };
            if !allowed_roles.iter().any(|allowed| allowed == &role) {
                return Err(Error::Denied);
            }
            if require_browser_allowed {
                let browser_ok = policy
                    .as_ref()
                    .is_some_and(|(_, _, allowed)| *allowed != 0)
                    && role == "client";
                if !browser_ok {
                    return Err(Error::Denied);
                }
            }
            Ok(AuthorizedPeer {
                node_id,
                role,
                name,
            })
        })
        .await
    }

    pub async fn list_devices(&self) -> Result<Vec<Value>> {
        self.work(move |s| {
            let mut stmt = s.store.db.prepare(
                "SELECT d.peer, d.node_id, d.role, d.name, d.capabilities, d.metadata, d.updated_at,
                        COALESCE(p.browser_allowed, 0)
                 FROM devices d
                 LEFT JOIN peer_policies p ON p.peer = d.peer
                 ORDER BY d.node_id, d.peer",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })?;
            let mut result = Vec::new();
            for row in rows {
                let (peer, node_id, role, name, caps, meta, updated_at, browser_allowed) = row?;
                let capabilities: Value = serde_json::from_str(&caps).unwrap_or_else(|_| json!([]));
                let metadata: Value = serde_json::from_str(&meta).unwrap_or_else(|_| json!({}));
                result.push(json!({
                    "peer": peer,
                    "node_id": node_id,
                    "role": role,
                    "name": name,
                    "capabilities": capabilities,
                    "metadata": metadata,
                    "updated_at": updated_at,
                    "browser_allowed": browser_allowed != 0,
                }));
            }
            Ok(result)
        })
        .await
    }
}
