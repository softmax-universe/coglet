//! Lease issuing, revocation and the bounded MCP request path (transport-neutral).
use super::{
    ADAPTER_NAME, AccountBinding, Clock, GATEWAY_PATH, GatewayPolicy, MAX_LEASE_TTL_SECS,
    SessionJournal, constant_time_eq, random_hex, sha256_hex, system_clock,
    vendor::{SessionSpec, UpstreamRequest, VendorError, VendorSession, VendorSessions},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

mod types;
pub use types::*;

struct Lease {
    id: String,
    node: String,
    server: String,
    account: Option<String>,
    tools: BTreeSet<String>,
    required_arguments: BTreeMap<String, BTreeMap<String, Value>>,
    expires: u64,
    vendor: VendorSession,
    revoked: AtomicBool,
    requests: AtomicU32,
    in_flight: AtomicU32,
    // Read and written only while holding dispatch.
    mcp_session: Mutex<Option<String>>,
    // Revocation retires this gate outside the global state lock.
    dispatch: Mutex<()>,
}
struct InFlight(Arc<Lease>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct State {
    policy: GatewayPolicy,
    // Changed under the same lock as publication/revocation. Lease IO cannot
    // publish authority derived from an earlier policy, even if restored later.
    policy_epoch: u64,
    /// SHA-256(token) -> lease. Raw tokens are never stored.
    leases: HashMap<String, Arc<Lease>>,
    audit: Vec<AuditRecord>,
    // Reservations remain charged until create/publication/cleanup returns,
    // even across a policy change or node revocation.
    creating: HashMap<String, usize>,
    attempts: HashMap<String, AttemptWindow>,
}

struct AttemptWindow {
    started: u64,
    attempts: u32,
}

/// Releases a vendor-creation reservation on every exit path (including panic).
struct CreationReservation<'a> {
    gateway: &'a Gateway,
    node: String,
}
impl Drop for CreationReservation<'_> {
    fn drop(&mut self) {
        let mut st = lock(&self.gateway.state);
        if let Some(count) = st.creating.get_mut(&self.node) {
            *count -= 1;
            if *count == 0 {
                st.creating.remove(&self.node);
            }
        }
    }
}

pub struct Gateway {
    state: Mutex<State>,
    vendor: Arc<dyn VendorSessions>,
    config: GatewayConfig,
    clock: Clock,
    journal: Arc<SessionJournal>,
    cleanup_healthy: AtomicBool,
    cleanup_dispatch: Mutex<()>,
    // Bounded by already-reserved journal obligations; never forget a failed
    // active->delete transition while this owner is alive.
    failed_retirements: Mutex<BTreeSet<String>>,
    // Lexical round-robin cursor, advanced even when retirement IO fails.
    retirement_cursor: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
// Never wrap on rejected traffic: once exhausted, a quota stays exhausted.
fn charge(counter: &AtomicU32, limit: u32) -> Result<(), GatewayError> {
    counter
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < limit).then(|| n + 1)
        })
        .map(|_| ())
        .map_err(|_| GatewayError::Exhausted)
}

mod protocol;
pub(crate) use protocol::bearer;
use protocol::{authorize_body, check_headers, filter_messages, sse_messages, visible_ascii};

impl Gateway {
    pub fn new(
        policy: GatewayPolicy,
        vendor: Arc<dyn VendorSessions>,
        config: GatewayConfig,
        clock: Option<Clock>,
    ) -> Result<Self, GatewayError> {
        let journal = Arc::new(SessionJournal::in_memory(config.max_total_leases)?);
        Self::with_journal(policy, vendor, config, clock, journal)
    }

    /// Production constructor: session custody survives restart, tokens do not.
    pub fn with_journal(
        policy: GatewayPolicy,
        vendor: Arc<dyn VendorSessions>,
        config: GatewayConfig,
        clock: Option<Clock>,
        journal: Arc<SessionJournal>,
    ) -> Result<Self, GatewayError> {
        if config.lease_ttl_secs == 0
            || config.lease_ttl_secs > MAX_LEASE_TTL_SECS
            || !config.public_gateway_url.starts_with("https://")
            || !config.public_gateway_url.ends_with(GATEWAY_PATH)
            || config.max_request_body == 0
            || config.max_leases_per_node == 0
            || config.max_total_leases == 0
            || config.max_lease_attempts_per_window == 0
            || config.lease_attempt_window_secs == 0
        {
            return Err(GatewayError::BadRequest("gateway config"));
        }
        Ok(Self {
            state: Mutex::new(State {
                policy,
                ..State::default()
            }),
            vendor,
            config,
            clock: clock.unwrap_or_else(system_clock),
            journal,
            cleanup_healthy: AtomicBool::new(true),
            cleanup_dispatch: Mutex::new(()),
            failed_retirements: Mutex::new(BTreeSet::new()),
            retirement_cursor: Mutex::new(None),
        })
    }

    pub fn config(&self) -> &GatewayConfig {
        &self.config
    }
    fn now(&self) -> u64 {
        (self.clock)()
    }
    fn record(
        &self,
        state: &mut State,
        kind: &'static str,
        lease: Option<&Lease>,
        tool: Option<&str>,
        outcome: impl Into<String>,
    ) {
        let rec = AuditRecord {
            at: self.now(),
            kind,
            lease_id: lease.map(|l| l.id.clone()),
            node: lease.map(|l| l.node.clone()),
            server: lease.map(|l| l.server.clone()),
            account: lease.and_then(|l| l.account.clone()),
            tool: tool.map(str::to_owned),
            outcome: outcome.into(),
        };
        state.audit.push(rec);
        if state.audit.len() > self.config.max_audit_records {
            let excess = state.audit.len() - self.config.max_audit_records;
            state.audit.drain(..excess);
        }
    }
    /// Non-secret audit trail (never contains tokens, keys or bodies).
    pub fn audit_snapshot(&self) -> Vec<AuditRecord> {
        lock(&self.state).audit.clone()
    }
    pub fn active_lease_count(&self) -> usize {
        let now = self.now();
        lock(&self.state)
            .leases
            .values()
            .filter(|l| !l.revoked.load(Ordering::SeqCst) && l.expires > now)
            .count()
    }

    fn retire_leases(&self, leases: Vec<Arc<Lease>>) {
        let mut ids = Vec::new();
        for lease in leases {
            // Flag is set before waiting, outside the global state lock. Existing
            // bounded attempts finish; queued attempts cannot cross admission.
            let _gate = lock(&lease.dispatch);
            ids.push(lease.vendor.session_id.clone());
        }
        self.delete_vendor_sessions(ids);
    }
    fn delete_vendor_sessions(&self, ids: Vec<String>) {
        let _serial = lock(&self.cleanup_dispatch);
        self.delete_vendor_sessions_serialized(ids);
    }
    // Caller owns cleanup_dispatch, including selection/cursor advancement on retry.
    fn delete_vendor_sessions_serialized(&self, ids: Vec<String>) {
        for id in ids {
            // Journal before attempting DELETE; failure never frees custody.
            if self.journal.deleting(&id).is_err() {
                lock(&self.failed_retirements).insert(id.clone());
                self.cleanup_healthy.store(false, Ordering::SeqCst);
            } else {
                lock(&self.failed_retirements).remove(&id);
            }
            if self.vendor.delete_session(&id).is_ok() {
                if self.journal.deleted(&id).is_err() {
                    self.cleanup_healthy.store(false, Ordering::SeqCst);
                } else {
                    lock(&self.failed_retirements).remove(&id);
                }
            }
        }
    }
    /// Retry at most 32 vendor deletions. Unknown creation outcomes cannot be
    /// retried safely and remain charged for operator reconciliation.
    /// Returns outstanding cleanup/unknown obligations, or usize::MAX on IO error.
    pub fn retry_vendor_deletions(&self) -> usize {
        let _serial = lock(&self.cleanup_dispatch);
        // Reserve half the batch for durable delete work. A persistent transition
        // fault must not monopolize retries or strand later failed retirements.
        let mut pending: BTreeSet<String> = {
            use std::ops::Bound::{Excluded, Unbounded};
            let failed = lock(&self.failed_retirements);
            let mut cursor = lock(&self.retirement_cursor);
            let selected: Vec<String> = match cursor.as_ref() {
                Some(after) => failed
                    .range((Excluded(after.clone()), Unbounded))
                    .chain(failed.range((Unbounded, std::ops::Bound::Included(after.clone()))))
                    .take(16)
                    .cloned()
                    .collect(),
                None => failed.iter().take(16).cloned().collect(),
            };
            *cursor = selected.last().cloned();
            selected.into_iter().collect()
        };
        match self.journal.pending(32 - pending.len()) {
            Ok(ids) => pending.extend(ids),
            Err(_) => {
                self.cleanup_healthy.store(false, Ordering::SeqCst);
            }
        }
        self.delete_vendor_sessions_serialized(pending.into_iter().collect());
        // A custody write fault is never a clean-shutdown signal. The latch
        // remains fail-closed until restart, even after best-effort live repair.
        if !self.cleanup_healthy.load(Ordering::SeqCst) {
            return usize::MAX;
        }
        self.journal.cleanup_count().unwrap_or(usize::MAX)
    }
    pub fn session_custody_counts(&self) -> Result<(usize, usize), GatewayError> {
        self.journal.counts()
    }
    /// Drop expired leases and delete their vendor sessions.
    pub fn sweep(&self) {
        let now = self.now();
        let mut doomed = Vec::new();
        {
            let mut st = lock(&self.state);
            let expired: Vec<String> = st
                .leases
                .iter()
                .filter(|(_, l)| l.expires <= now || l.revoked.load(Ordering::SeqCst))
                .map(|(k, _)| k.clone())
                .collect();
            for k in expired {
                if let Some(l) = st.leases.remove(&k) {
                    l.revoked.store(true, Ordering::SeqCst);
                    doomed.push(l.clone());
                    self.record(&mut st, "lease.expired", Some(&l), None, "swept");
                }
            }
        }
        self.retire_leases(doomed);
    }

    fn revoke_where(
        &self,
        kind: &'static str,
        pred: impl Fn(&Lease, &GatewayPolicy) -> bool,
    ) -> usize {
        let mut doomed = Vec::new();
        {
            let mut st = lock(&self.state);
            st.policy_epoch = st.policy_epoch.wrapping_add(1);
            let keys: Vec<String> = st
                .leases
                .iter()
                .filter(|(_, l)| pred(l, &st.policy))
                .map(|(k, _)| k.clone())
                .collect();
            for k in keys {
                if let Some(l) = st.leases.remove(&k) {
                    l.revoked.store(true, Ordering::SeqCst);
                    doomed.push(l.clone());
                    self.record(&mut st, kind, Some(&l), None, "revoked");
                }
            }
        }
        let n = doomed.len();
        self.retire_leases(doomed);
        n
    }
    pub fn revoke_lease(&self, lease_id: &str) -> usize {
        self.revoke_where("lease.revoke", |l, _| l.id == lease_id)
    }
    pub fn revoke_node(&self, node: &str) -> usize {
        self.revoke_where("node.revoke", |l, _| l.node == node)
    }
    /// A node revokes the lease named by its own token (`REVOKE_PATH`).
    pub fn revoke_by_token(&self, token: &str) -> Result<(), GatewayError> {
        let hash = sha256_hex(token);
        let id = lock(&self.state)
            .leases
            .get(&hash)
            .map(|l| l.id.clone())
            .ok_or(GatewayError::Unauthenticated)?;
        self.revoke_lease(&id);
        Ok(())
    }
    /// Replace hub policy. Leases whose node, server, account or reviewed tool set
    /// changed or disappeared are revoked, mirroring the host manifest rule that a
    /// changed tool revokes outstanding authority.
    pub fn update_policy(&self, policy: GatewayPolicy) -> usize {
        // Conservative invalidation: credential rotation, account remapping and
        // vendor-user changes matter too, not just account labels/tool names.
        let ids = {
            let mut st = lock(&self.state);
            st.policy_epoch = st.policy_epoch.wrapping_add(1);
            st.attempts
                .retain(|node, _| policy.nodes.contains_key(node));
            st.policy = policy;
            let leases: Vec<_> = st.leases.drain().map(|(_, l)| l).collect();
            let mut ids = Vec::new();
            for lease in leases {
                lease.revoked.store(true, Ordering::SeqCst);
                ids.push(lease.clone());
                self.record(&mut st, "policy.revoke", Some(&lease), None, "revoked");
            }
            ids
        };
        let count = ids.len();
        self.retire_leases(ids);
        count
    }

    fn authenticate_node(&self, st: &State, credential: &str) -> Option<String> {
        let hash = sha256_hex(credential);
        let want = hex::decode(&hash).ok()?;
        // Compare against every node (no early exit on match) to avoid a timing oracle.
        let mut found = None;
        let mut matches = 0usize;
        for (id, node) in &st.policy.nodes {
            if constant_time_eq(&node.credential_sha256, &want) {
                matches += 1;
                found = Some(id.clone());
            }
        }
        // Fail closed for both initial and replacement policies. A credential
        // must identify exactly one node, never the last BTreeMap entry.
        if matches == 1 { found } else { None }
    }

    /// `POST leaseEndpoint`: node-authenticated; mints a hub-side vendor session and a
    /// random bounded token.
    pub fn issue_lease(
        &self,
        node_credential: &str,
        request: &LeaseRequest,
    ) -> Result<LeaseGrant, GatewayError> {
        let (node, server, binding, policy_epoch, _reservation): (
            String,
            super::ServerPolicy,
            Option<AccountBinding>,
            u64,
            CreationReservation<'_>,
        ) = {
            let mut st = lock(&self.state);
            let node = self
                .authenticate_node(&st, node_credential)
                .ok_or(GatewayError::Unauthenticated)?;
            if request.adapter != ADAPTER_NAME {
                return Err(GatewayError::BadRequest("adapter"));
            }
            let server = st
                .policy
                .servers
                .get(&request.server)
                .ok_or(GatewayError::BadRequest("unknown server"))?
                .clone();
            if !server.nodes.contains(&node) {
                return Err(GatewayError::Denied);
            }
            let binding = match &request.account {
                None => None,
                Some(a) => Some(
                    server
                        .accounts
                        .iter()
                        .find(|b| &b.id == a)
                        .ok_or(GatewayError::BadRequest("unknown account"))?
                        .clone(),
                ),
            };
            let active = st.leases.values().filter(|l| l.node == node).count();
            let creating = st.creating.get(&node).copied().unwrap_or(0);
            if active + creating >= self.config.max_leases_per_node
                || st.leases.len() + st.creating.values().sum::<usize>()
                    >= self.config.max_total_leases
            {
                return Err(GatewayError::Exhausted);
            }
            let now = self.now();
            let window = st.attempts.entry(node.clone()).or_insert(AttemptWindow {
                started: now,
                attempts: 0,
            });
            // Clock rollback does not replenish the attempt budget.
            if now.saturating_sub(window.started) >= self.config.lease_attempt_window_secs {
                window.started = now;
                window.attempts = 0;
            }
            if window.attempts >= self.config.max_lease_attempts_per_window {
                return Err(GatewayError::Exhausted);
            }
            window.attempts += 1;
            *st.creating.entry(node.clone()).or_default() += 1;
            let reservation = CreationReservation {
                gateway: self,
                node: node.clone(),
            };
            (node, server, binding, st.policy_epoch, reservation)
        };
        if !self.cleanup_healthy.load(Ordering::SeqCst) {
            return Err(GatewayError::Unavailable);
        }
        let intent = self.journal.begin()?;
        let vendor = self
            .vendor
            .create_session(&SessionSpec {
                user_id: server.vendor_user_id.clone(),
                toolkit: server.toolkit.clone(),
                tools: server.reviewed_tools.clone(),
                connected_account_id: binding.as_ref().map(|b| b.connected_account_id.clone()),
            })
            .map_err(|e| match e {
                VendorError::Rejected(_)
                | VendorError::InvalidResponse
                | VendorError::SecretEcho => GatewayError::Upstream,
                _ => GatewayError::Unavailable,
            })?;
        if let Err(error) = self.journal.created(&intent, &vendor.session_id) {
            // A durable 'creating' record remains if recording the id fails.
            // Stop issuing, and best-effort delete this now-known external session.
            self.cleanup_healthy.store(false, Ordering::SeqCst);
            self.delete_vendor_sessions(vec![vendor.session_id]);
            return Err(error);
        }
        let token = format!(
            "sml1_{}",
            random_hex(32).inspect_err(|_| {
                self.delete_vendor_sessions(vec![vendor.session_id.clone()]);
            })?
        );
        let id = random_hex(8).inspect_err(|_| {
            self.delete_vendor_sessions(vec![vendor.session_id.clone()]);
        })?;
        let expires = self.now().saturating_add(self.config.lease_ttl_secs);
        let lease = Arc::new(Lease {
            id: id.clone(),
            node: node.clone(),
            server: request.server.clone(),
            account: binding.as_ref().map(|b| b.id.clone()),
            tools: server.reviewed_tools.clone(),
            required_arguments: server.required_arguments.clone(),
            expires,
            vendor: vendor.clone(),
            revoked: AtomicBool::new(false),
            requests: AtomicU32::new(0),
            in_flight: AtomicU32::new(0),
            mcp_session: Mutex::new(None),
            dispatch: Mutex::new(()),
        });
        {
            let mut st = lock(&self.state);
            if st.policy_epoch != policy_epoch {
                drop(st);
                self.delete_vendor_sessions(vec![vendor.session_id]);
                return Err(GatewayError::Denied);
            }
            if st.leases.values().filter(|l| l.node == node).count()
                >= self.config.max_leases_per_node
            {
                drop(st);
                self.delete_vendor_sessions(vec![vendor.session_id]);
                return Err(GatewayError::Exhausted);
            }
            st.leases.insert(sha256_hex(&token), lease.clone());
            self.record(&mut st, "lease.issue", Some(&lease), None, "issued");
        }
        let accounts = server
            .accounts
            .iter()
            .map(|a| json!({"id": a.id, "label": a.label}))
            .collect();
        let mut headers = HashMap::new();
        headers.insert("Authorization".to_owned(), format!("Bearer {token}"));
        Ok(LeaseGrant {
            endpoint: self.config.public_gateway_url.clone(),
            headers,
            expires_unix_seconds: expires,
            accounts,
            secrets: vec![token],
            selected_account: binding.map(|b| b.id),
            lease_id: id,
        })
    }

    fn live_lease(&self, token: &str) -> Result<Arc<Lease>, GatewayError> {
        let hash = sha256_hex(token);
        let lease = lock(&self.state)
            .leases
            .get(&hash)
            .cloned()
            .ok_or(GatewayError::Unauthenticated)?;
        if lease.revoked.load(Ordering::SeqCst) || lease.expires <= self.now() {
            return Err(GatewayError::Unauthenticated);
        }
        Ok(lease)
    }

    /// The MCP gateway request path. At most one upstream attempt.
    pub fn handle_gateway(&self, req: GatewayRequest) -> Result<GatewayResponse, GatewayError> {
        // Pre-auth failures must not evict privileged audit records.
        self.handle_gateway_inner(
            &req,
            #[cfg(test)]
            || {},
        )
    }
    fn handle_gateway_inner(
        &self,
        req: &GatewayRequest,
        #[cfg(test)] before_dispatch: impl FnOnce(),
    ) -> Result<GatewayResponse, GatewayError> {
        if req.method != "POST" {
            return Err(GatewayError::MethodNotAllowed);
        }
        let headers = check_headers(&req.headers)?;
        let lease = self.live_lease(&headers.bearer)?;
        let call =
            authorize_body(&lease, &req.body, self.config.max_request_body).inspect_err(|e| {
                let mut st = lock(&self.state);
                self.record(&mut st, "gateway.deny", Some(&lease), None, e.code());
            })?;

        // Quota + concurrency admission.
        charge(&lease.requests, self.config.max_requests_per_lease)?;
        charge(&lease.in_flight, self.config.max_in_flight_per_lease)?;
        let _guard = InFlight(lease.clone());

        #[cfg(test)]
        before_dispatch();
        let _dispatch = lock(&lease.dispatch);
        let now = self.now();
        if lease.revoked.load(Ordering::SeqCst) || lease.expires <= now {
            return Err(GatewayError::Unauthenticated);
        }

        // Validate and update the session under the same dispatch guard as the
        // upstream attempt. A queued request must see any preceding reinitialize.
        let upstream_session = if call.method == "initialize" {
            None
        } else {
            let recorded = lock(&lease.mcp_session).clone();
            if recorded != headers.session_id {
                return Err(GatewayError::NotFound);
            }
            recorded
        };
        let remaining = lease.expires.saturating_sub(now).max(1);
        let timeout = self
            .config
            .upstream_timeout
            .min(Duration::from_secs(remaining));
        let upstream = self
            .vendor
            .forward(
                &lease.vendor,
                UpstreamRequest {
                    // Forward exactly the interpretation authorized above, not a
                    // duplicate-key representation an upstream parser may differ on.
                    body: serde_json::to_vec(
                        &serde_json::from_slice::<Value>(&req.body)
                            .map_err(|_| GatewayError::BadRequest("json"))?,
                    )
                    .map_err(|_| GatewayError::BadRequest("json"))?,
                    mcp_session_id: upstream_session,
                    protocol_version: headers.protocol_version.clone(),
                    timeout,
                },
            )
            .map_err(|_| GatewayError::Upstream)?;

        // Revocation and expiry also apply to calls already in flight.
        if lease.revoked.load(Ordering::SeqCst) || lease.expires <= self.now() {
            return Err(GatewayError::Unauthenticated);
        }
        if upstream.status == 404 {
            *lock(&lease.mcp_session) = None;
            return Err(GatewayError::NotFound);
        }
        if !(upstream.status == 200 || upstream.status == 202) {
            return Err(GatewayError::Upstream);
        }
        let media = upstream.content_type.as_deref().map(|c| {
            c.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        });
        let messages = if upstream.body.is_empty() {
            Vec::new()
        } else {
            match media.as_deref() {
                Some("application/json") => {
                    vec![
                        serde_json::from_slice(&upstream.body)
                            .map_err(|_| GatewayError::Upstream)?,
                    ]
                }
                Some("text/event-stream") => sse_messages(&upstream.body)?,
                _ => return Err(GatewayError::Upstream),
            }
        };
        let messages = filter_messages(&lease, &call, messages)?;
        let status;
        let mut body = Vec::new();
        let mut content_type = None;
        if call.id.is_none() {
            // Notifications get 202 and nothing else.
            status = 202;
        } else {
            let response = messages
                .into_iter()
                .find(|m| m.get("id").is_some())
                .ok_or(GatewayError::Upstream)?;
            body = serde_json::to_vec(&response).map_err(|_| GatewayError::Upstream)?;
            content_type = Some("application/json");
            status = 200;
        }
        let mut session_header = None;
        if call.method == "initialize" {
            let valid = upstream
                .mcp_session_id
                .as_deref()
                .filter(|s| visible_ascii(s, 128));
            if upstream.mcp_session_id.is_some() && valid.is_none() {
                return Err(GatewayError::Upstream);
            }
            *lock(&lease.mcp_session) = valid.map(str::to_owned);
            session_header = valid.map(str::to_owned);
        }
        {
            let mut st = lock(&self.state);
            self.record(
                &mut st,
                "gateway.forward",
                Some(&lease),
                call.tool.as_deref(),
                call.method.clone(),
            );
        }
        Ok(GatewayResponse {
            status,
            content_type,
            mcp_session_id: session_header,
            body,
        })
    }
}
#[cfg(test)]
#[path = "session_tests.rs"]
mod session_tests;

#[cfg(test)]
mod quota_tests {
    use super::*;

    #[test]
    fn exhausted_counters_do_not_wrap_or_replenish() {
        let count = AtomicU32::new(u32::MAX - 1);
        charge(&count, u32::MAX).unwrap();
        for _ in 0..4 {
            assert_eq!(charge(&count, u32::MAX), Err(GatewayError::Exhausted));
            assert_eq!(count.load(Ordering::SeqCst), u32::MAX);
        }
        let zero = AtomicU32::new(0);
        assert_eq!(charge(&zero, 0), Err(GatewayError::Exhausted));
        assert_eq!(zero.load(Ordering::SeqCst), 0);
    }
}
