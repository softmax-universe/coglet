//! Read-only original Work relay. The app owns the runtime control reader;
//! this service has a DISTINCT inherited socketpair endpoint, never the runtime fd.
use super::*;
#[cfg(test)]
#[path = "work_clock_tests.rs"]
mod tests;
use crate::work_router::{WitnessPin, WorkLink, WorkRole};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    peering::{PeerClockSample, PeeringBinding},
    transport::TransportError,
};
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    os::fd::{FromRawFd, RawFd},
    os::unix::net::UnixStream,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Trusted startup descriptor; installed app always maps its anonymous socket to 4.
    pub fd: RawFd,
    pub coglet: String,
}
pub(super) struct Source {
    coglet: String,
    socket: Mutex<Option<UnixStream>>,
}
fn failure() -> TransportError {
    TransportError("original Work clock unavailable".into())
}
// Only call-site literals are accepted; no request, pin, payload or error text.
fn refused_at(stage: &'static str) -> TransportError {
    eprintln!("original Work clock refused: {stage}");
    failure()
}
fn digest(value: &Value) -> crate::Result<String> {
    Ok(hex::encode(Sha256::digest(
        coglet_proto::wire::encode(value).map_err(|_| Error::Invalid)?,
    )))
}
impl Source {
    pub fn open(settings: Settings) -> crate::Result<Self> {
        if settings.fd != 4 || settings.coglet.is_empty() {
            return Err(Error::Invalid);
        }
        // The launcher deliberately dup2s its endpoint onto fd4 (clearing
        // CLOEXEC). Fence BOTH the inherited endpoint and our retained copy so
        // later provider/validator children cannot acquire relay custody.
        let flags = unsafe { libc::fcntl(settings.fd, libc::F_GETFD) };
        if flags < 0
            || unsafe { libc::fcntl(settings.fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
        {
            return Err(Error::Unavailable);
        }
        let fd = unsafe { libc::fcntl(settings.fd, libc::F_DUPFD_CLOEXEC, 5) };
        if fd < 0 {
            return Err(Error::Unavailable);
        }
        let socket = unsafe { UnixStream::from_raw_fd(fd) };
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| Error::Unavailable)?;
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| Error::Unavailable)?;
        Ok(Self {
            coglet: settings.coglet,
            socket: Mutex::new(Some(socket)),
        })
    }
    fn sample(
        &self,
        request: &str,
        pin: &str,
    ) -> std::result::Result<PeerClockSample, TransportError> {
        let mut guard = self.socket.try_lock().map_err(|_| failure())?;
        let result = (|| {
            let socket = guard.as_mut().ok_or_else(failure)?;
            let until = Instant::now() + Duration::from_secs(2);
            let mut frame = vec![84];
            frame.extend_from_slice(request.as_bytes());
            frame.extend_from_slice(pin.as_bytes());
            if frame.len() != 97 {
                return Err(failure());
            }
            socket
                .write_all(&(97u32.to_be_bytes()))
                .map_err(|_| failure())?;
            socket.write_all(&frame).map_err(|_| failure())?;
            let mut marker = [0];
            read_until(socket, &mut marker, until)?;
            if marker == [82] {
                return Ok(None);
            }
            if marker != [84] {
                return Err(failure());
            }
            let mut body = [0; 176];
            read_until(socket, &mut body, until)?;
            if &body[..32] != request.as_bytes() || &body[32..96] != pin.as_bytes() {
                return Err(failure());
            }
            Ok(Some(PeerClockSample {
                coglet: self.coglet.clone(),
                anchor: hex::encode(&body[96..128]),
                instance: hex::encode(&body[128..160]),
                logical_us: u64::from_be_bytes(body[160..168].try_into().unwrap()),
                continuous_us: u64::from_be_bytes(body[168..176].try_into().unwrap()),
            }))
        })();
        match result {
            Ok(Some(sample)) => Ok(sample),
            Ok(None) => Err(failure()),
            Err(e) => {
                *guard = None;
                Err(e)
            }
        }
    }
}

fn read_until(
    socket: &mut UnixStream,
    mut bytes: &mut [u8],
    until: Instant,
) -> std::result::Result<(), TransportError> {
    while !bytes.is_empty() {
        let remaining = until
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(failure)?;
        match socket.set_read_timeout(Some(remaining)) {
            Ok(()) => {}
            // Darwin returns EINVAL once the peer has shut down. The reply may
            // still be buffered, and reading it can no longer block.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {}
            Err(_) => return Err(failure()),
        }
        match socket.read(bytes) {
            Ok(0) => return Err(failure()),
            Ok(n) => {
                bytes = &mut bytes[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // Inherited nonblocking endpoints ignore SO_RCVTIMEO. Keep the
                // original absolute deadline across fragmented replies.
                std::thread::sleep(remaining.min(Duration::from_millis(1)));
            }
            Err(_) => return Err(failure()),
        }
    }
    Ok(())
}

/// Current durable join, not a cached authorization boolean. The accepted
/// Surface envelope is used only for immutable args/correlation, never its outer clock.
fn current(
    store: &mut Store,
    local: EndpointId,
    peer: EndpointId,
    coglet: &str,
    request: &str,
    pin: &str,
) -> crate::Result<Value> {
    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let now = crate::memory_boundary::clock(
        &tx,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
    )?;
    let row: (String,String,String,String,String) = tx.query_row(
        "SELECT i.body,l.body,i.witness_digest,a.envelope,a.correlation FROM work_router_items i JOIN work_router_links l ON l.link=i.link JOIN work_adapter_actions a ON a.request=i.request AND a.coglet=l.origin AND a.accepted=1 AND a.capability='intent.request' WHERE i.role='origin' AND i.request=?1 AND l.active=1 AND i.state IN ('admitted','accepted') AND i.cancel=0 AND i.terminal IS NULL",
        [request], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or(Error::Denied)?;
    let body: Value = serde_json::from_str(&row.0)?;
    let link: WorkLink = serde_json::from_str(&row.1)?;
    let retained: Value = serde_json::from_str(&row.3)?;
    let envelope = &retained["act"]["action"];
    if link.role != WorkRole::Origin
        || link.private.is_some()
        || link.origin != coglet
        || link.witness.target != coglet
        || link.local_router != format!("hub:{local}")
        || link.remote_router != format!("hub:{peer}")
        || body["request"] != request
        || body["owner"] != link.owner
        || body["executor"] != link.executor
        || envelope["args"] != body
        || envelope["correlation_id"] != row.4
        || envelope["coglet"] != coglet
        || digest(&serde_json::to_value(&link.witness)?)? != row.2
        || digest(&json!({"origin":coglet,"request":body,"correlation":row.4}))? != pin
    {
        return Err(Error::Denied);
    }
    authorize(&tx, &link.witness, now)?;
    let mut witnesses = vec![link.witness.clone()];
    // Catalog registration confers no operations: recheck BOTH retained witnesses.
    let catalog: Option<(String,String)> = tx.query_row("SELECT registrar,consumer FROM work_catalog_bindings WHERE link=(SELECT link FROM work_router_items WHERE role='origin' AND request=?1)", [request], |r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((registrar, consumer)) = catalog {
        let registrar: WitnessPin = serde_json::from_str(&registrar)?;
        let consumer: WitnessPin = serde_json::from_str(&consumer)?;
        if consumer != link.witness
            || registrar.method != "manage.write"
            || registrar.target != consumer.target
            || registrar.hub != consumer.hub
            || registrar.device != consumer.device
        {
            return Err(Error::Denied);
        }
        authorize(&tx, &registrar, now)?;
        witnesses.push(registrar);
    }
    // Recheck the exact retained transport identity. New ordinary native routes
    // carry the original action correlation; historical prepared bytes remain
    // request-keyed and must not be rewritten during a read-only observation.
    let route_correlation: String = tx.query_row(
        "SELECT corr FROM work_router_msgs WHERE role='origin' AND request=?1 AND kind='request'",
        [request], |r| r.get(0),
    ).optional()?.unwrap_or_else(|| request.to_owned());
    let mut outbound = json!({"method":"peer.route","correlation_id":route_correlation,"household":link.household,
        "sender":link.local_router,"receiver":link.remote_router,"origin":link.origin,"target":link.executor,
        "actor":link.send_actor,"capability":"intent.request","deadline":body["deadline"],"payload":body});
    if let Some(ticket) = &link.send_ticket {
        outbound["ticket"] = json!(ticket);
    }
    crate::peering::prepare_outbound_in(&tx, true, outbound, None, true)?;
    let outbound_key = format!(
        "{}|{}|{}|{}|{}|intent.request",
        link.household, link.local_router, link.remote_router, link.origin, link.executor
    );
    let nonpublic: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM peering_private_records WHERE route_key=?1 AND classification!='public')", [&outbound_key], |r|r.get(0))?;
    if nonpublic {
        return Err(Error::Denied);
    }
    // This peer is the exact executor of the reverse report path, with current
    // bilateral pins, attestation, four policy layers, private gate and kill latch.
    crate::peering::authorize_disclosure_in(
        &tx,
        &crate::peering::PeerRoutePin {
            household: link.household.clone(),
            sender: link.remote_router.clone(),
            receiver: link.local_router.clone(),
            origin: link.executor.clone(),
            target: link.origin.clone(),
            capability: "intent.report".into(),
        },
        &link.recv_actor,
        link.recv_ticket.as_deref(),
        None,
        true,
    )?;
    let attending: String = tx.query_row("SELECT attending FROM peering_links WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1", rusqlite::params![link.household,link.local_router,link.remote_router], |r| r.get(0))?;
    let snapshot =
        json!({"link":link,"body":body,"envelope":envelope,"witness":row.2,"attending":attending});
    // No operation, audit, message or assignment mutation. Persist only the shared
    // Unix anti-rollback high-water used by every other Authority boundary.
    let fresh = crate::memory_boundary::clock(
        &tx,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
    )?;
    for witness in &witnesses {
        authorize(&tx, witness, fresh)?;
    }
    tx.commit()?;
    Ok(snapshot)
}
fn authorize(tx: &rusqlite::Transaction<'_>, p: &WitnessPin, now: u64) -> crate::Result<()> {
    let _window = Authority::authorize_runtime_window_in(
        tx,
        p.hub.parse().map_err(|_| Error::Invalid)?,
        p.device.parse().map_err(|_| Error::Invalid)?,
        &p.target,
        &Scope {
            actor: p.actor.clone(),
            ticket: p.ticket.clone(),
        },
        &Grant {
            method: p.method.clone(),
            target: Some(p.target.clone()),
            expires: p.expires,
            generation: p.generation,
        },
        p.delegation_generation,
        Some(now),
    )?;
    Ok(())
}
impl Service {
    pub(super) async fn original_work_sample(
        &self,
        binding: PeeringBinding,
        coglet: &str,
        request: &str,
        pin: &str,
    ) -> std::result::Result<PeerClockSample, TransportError> {
        let source = self
            .work_clock
            .clone()
            .ok_or_else(|| refused_at("source_missing"))?;
        if source.coglet != coglet
            || !binding.is_current()
            || binding.local() != self.local
            || !self.links.contains_key(&binding.peer())
        {
            return Err(refused_at("peer_binding"));
        }
        let peer_pin = self
            .links
            .get(&binding.peer())
            .cloned()
            .ok_or_else(|| refused_at("peer_missing"))?;
        let permit = self
            .operations
            .clone()
            .try_acquire_owned()
            .map_err(|_| refused_at("capacity"))?;
        let (store, local, coglet, request, pin) = (
            self.router.store().clone(),
            self.local,
            coglet.to_owned(),
            request.to_owned(),
            pin.to_owned(),
        );
        tokio::task::spawn_blocking(move || {
            // Cancellation of the async caller must not release capacity while
            // this bounded native exchange still owns a blocking worker.
            let _permit = permit;
            let started = Instant::now();
            if !binding.is_current() {
                return Err(refused_at("peer_retired"));
            }
            let before = current(
                &mut *store.try_lock().map_err(|_| refused_at("store_busy"))?,
                local,
                binding.peer(),
                &coglet,
                &request,
                &pin,
            )
            .map_err(|_| refused_at("store_before"))?;
            if before["attending"] != peer_pin.attending
                || before["link"]["household"] != peer_pin.household
            {
                return Err(refused_at("store_peer_mismatch"));
            }
            let (boot, start) = coglet_runtime::supervisor_clock_sample().map_err(|_| failure())?;
            let sample = source
                .sample(&request, &pin)
                .map_err(|_| refused_at("native_sample"))?;
            let (after_boot, end) =
                coglet_runtime::supervisor_clock_sample().map_err(|_| failure())?;
            if boot != after_boot
                || end.checked_sub(start).is_none_or(|age| age >= 3_000_000)
                || sample.continuous_us < start
                || sample.continuous_us > end
            {
                return Err(refused_at("native_bracket"));
            }
            let after = current(
                &mut *store.try_lock().map_err(|_| refused_at("store_busy"))?,
                local,
                binding.peer(),
                &coglet,
                &request,
                &pin,
            )
            .map_err(|_| refused_at("store_after"))?;
            if before != after
                || !binding.is_current()
                || started.elapsed() >= Duration::from_secs(3)
            {
                return Err(refused_at("source_changed"));
            }
            Ok(sample)
        })
        .await
        .map_err(|_| failure())?
    }
}
