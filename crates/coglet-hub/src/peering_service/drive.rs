//! Opt-in nonprivate daemon dispatch. No executor, runtime clock discovery or reconnection.
use super::*;
use crate::work_router::{
    MsgKind, WorkClock, WorkRole,
    drive::{LiveDriver, LiveLimits},
};
use rusqlite::OptionalExtension;
use std::time::{SystemTime, UNIX_EPOCH};

/// A trusted supervisor supplies a fresh receiving-runtime clock mapping for
/// this single daemon lifetime. Epochs are burned before listening and cannot
/// be reused. Existing work requires explicit receipt recovery, not a guessed
/// clock continuation. A remote may connect only once while drive is enabled.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub epoch: String,
    pub initial_logical_us: u64,
    /// Exact same-host sample paired with initial_logical_us; no peer mapping.
    #[serde(default)]
    pub runtime_continuous_at_sample_us: Option<u64>,
    pub peers: BTreeMap<String, Peer>,
    #[serde(default)]
    pub work_barrier: Option<coglet_runtime::WorkBarrierEndpoint>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub receiver_clock_offset: i64,
    /// Empty: accept only. Nonempty: one dial attempt, never reconnect.
    #[serde(default)]
    pub addresses: Vec<std::net::SocketAddr>,
}

pub(super) struct Driver {
    pub clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    peers: BTreeMap<EndpointId, LiveDriver>,
    pub dial: Vec<iroh::EndpointAddr>,
    used: Mutex<std::collections::BTreeSet<EndpointId>>,
}

impl Driver {
    pub fn open(
        store: &mut Store,
        settings: Settings,
        links: &BTreeMap<EndpointId, PeerLinkPin>,
    ) -> crate::Result<Self> {
        if settings.epoch.len() != 32
            || !settings
                .epoch
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || settings.peers.is_empty()
            || settings.peers.len() > 8
        {
            return Err(Error::Invalid);
        }
        for (peer, config) in &settings.peers {
            if config.addresses.len() > 8 {
                return Err(Error::Invalid);
            }
            if !links.values().any(|p| &p.remote_router == peer) {
                return Err(Error::Denied);
            }
        }
        let native = settings
            .runtime_continuous_at_sample_us
            .map(crate::work_service::NativeEpoch::new)
            .transpose()?;
        let tx = store
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS work_service_epochs(epoch TEXT PRIMARY KEY NOT NULL);
            CREATE TRIGGER IF NOT EXISTS work_service_epochs_i BEFORE INSERT ON work_service_epochs WHEN EXISTS(SELECT 1 FROM work_service_epochs WHERE epoch=NEW.epoch) BEGIN SELECT RAISE(ABORT,'epoch reuse'); END;
            CREATE TRIGGER IF NOT EXISTS work_service_epochs_u BEFORE UPDATE ON work_service_epochs BEGIN SELECT RAISE(ABORT,'epoch custody'); END;
            CREATE TRIGGER IF NOT EXISTS work_service_epochs_d BEFORE DELETE ON work_service_epochs BEGIN SELECT RAISE(ABORT,'epoch custody'); END;")?;
        let retired = crate::work_router::retirement::startup(
            &tx,
            settings.work_barrier.as_ref(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs()),
        )?;
        let exempt = retired.as_ref().map(|(request, _)| request.as_str());
        let existing: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM work_router_items i
                WHERE NOT (
                    (i.role='executor' AND i.request IS ?1) OR
                    (i.role='origin' AND i.state IN ('reported','returned'))
                    OR (i.role='executor' AND i.state IN ('terminal','returned') AND EXISTS(
                        SELECT 1 FROM work_router_msgs m
                        WHERE m.role='executor' AND m.request=i.request AND m.kind='report' AND m.state='accepted'
                    ))
                )
            )
            OR EXISTS(
                SELECT 1 FROM work_router_msgs m
                JOIN work_router_items i ON i.role=m.role AND i.request=m.request
                WHERE m.state IN ('prepared','attempted','unknown')
            )
            OR EXISTS(SELECT 1 FROM work_router_staged)
            OR EXISTS(SELECT 1 FROM peering_inbox)",
            [exempt],
            |r| r.get(0),
        )?;
        let used: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_service_epochs WHERE epoch=?1)",
            [&settings.epoch],
            |r| r.get(0),
        )?;
        let total: i64 =
            tx.query_row("SELECT count(*) FROM work_service_epochs", [], |r| r.get(0))?;
        if total >= 1024 {
            return Err(Error::Full);
        }
        if existing || used {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO work_service_epochs(epoch) VALUES(?1)",
            [&settings.epoch],
        )?;
        crate::audit(
            &tx,
            json!({"method":"work_service.epoch","epoch":settings.epoch,"outcome":"reserved"}),
        )?;
        tx.commit()?;
        if let Some((_, guard)) = retired {
            guard.finish().map_err(|_| Error::Denied)?;
        }
        let started = Instant::now();
        let initial = settings.initial_logical_us;
        let clock: Arc<dyn Fn() -> Option<u64> + Send + Sync> = Arc::new(move || {
            let elapsed = match native {
                Some(native) => native.elapsed()?,
                None => started.elapsed(),
            };
            initial.checked_add(u64::try_from(elapsed.as_micros()).ok()?)
        });
        let mut peers = BTreeMap::new();
        let mut dial = Vec::new();
        for (remote, peer) in settings.peers {
            let id = links
                .iter()
                .find(|(_, p)| p.remote_router == remote)
                .ok_or(Error::Denied)?
                .0;
            if !peer.addresses.is_empty() {
                let mut addr = iroh::EndpointAddr::new(*id);
                for ip in peer.addresses {
                    addr = addr.with_ip_addr(ip);
                }
                dial.push(addr);
            }
            let c = clock.clone();
            let sample = Arc::new(move || WorkClock {
                unix_s: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|v| v.as_secs()),
                logical_us: c(),
            });
            peers.insert(
                *id,
                LiveDriver::new(
                    sample,
                    Some(peer.receiver_clock_offset),
                    LiveLimits {
                        max_in_flight: 4,
                        ..LiveLimits::default()
                    },
                )?,
            );
        }
        Ok(Self {
            clock,
            peers,
            dial,
            used: Mutex::default(),
        })
    }
    /// The first connection consumes the mapping even if enrollment fails.
    /// QUIC authenticates the peer but cannot prove its receiving-runtime epoch.
    pub fn acquire(&self, peer: EndpointId) -> crate::Result<Option<LiveDriver>> {
        let Some(driver) = self.peers.get(&peer) else {
            return Ok(None);
        };
        if !self
            .used
            .lock()
            .map_err(|_| Error::Unavailable)?
            .insert(peer)
        {
            return Err(Error::Denied);
        }
        Ok(Some(driver.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    role: WorkRole,
    request: String,
    kind: MsgKind,
}

/// Metadata selection only. Selection is NOT authority; LiveDriver rechecks
/// current durable Witness, all pins, deadline and disclosure before sending.
/// Never call recover() while another live driver may own attempted messages.
fn pending(store: &Store, remote: &str) -> crate::Result<Vec<Job>> {
    let mut q = store.db.prepare("SELECT i.role,i.request,i.state,i.cancel,i.attempted,i.terminal IS NOT NULL FROM work_router_items i JOIN work_router_links l ON l.link=i.link WHERE l.active=1 AND json_extract(l.body,'$.remote_router')=?1 AND json_extract(l.body,'$.private') IS NULL AND ((i.role='origin' AND (i.state='admitted' OR (i.cancel=1 AND i.attempted=1))) OR (i.role='executor' AND i.state='terminal' AND NOT EXISTS(SELECT 1 FROM work_report_fences f WHERE f.request=i.request))) ORDER BY i.request")?;
    let rows = q
        .query_map([remote], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for (role, request, state, cancel, attempted, _terminal) in rows {
        let job = match role.as_str() {
            "origin" if cancel && attempted => Some((WorkRole::Origin, MsgKind::Cancel)),
            "origin" if state == "admitted" && !cancel => {
                Some((WorkRole::Origin, MsgKind::Request))
            }
            "executor" if state == "terminal" => Some((WorkRole::Executor, MsgKind::Report)),
            _ => None,
        };
        if let Some((role, kind)) = job {
            // One role/kind per item; attempted is child-owned, refused needs
            // an operator, and accepted is already durable remote admission.
            let message: Option<String> = store
                .db
                .query_row(
                    "SELECT state FROM work_router_msgs WHERE role=?1 AND request=?2 AND kind=?3",
                    rusqlite::params![role_name(role), request, kind_name(kind)],
                    |r| r.get(0),
                )
                .optional()?;
            if message
                .as_deref()
                .is_none_or(|s| matches!(s, "prepared" | "unknown"))
            {
                out.push(Job {
                    role,
                    request,
                    kind,
                });
            }
        }
    }
    Ok(out)
}
fn role_name(role: WorkRole) -> &'static str {
    match role {
        WorkRole::Origin => "origin",
        WorkRole::Executor => "executor",
    }
}
fn kind_name(kind: MsgKind) -> &'static str {
    match kind {
        MsgKind::Request => "request",
        MsgKind::Cancel => "cancel",
        MsgKind::Report => "report",
    }
}

pub(super) async fn run(
    service: Arc<Service>,
    session: PeeringSession,
    driver: LiveDriver,
    remote: String,
) {
    let mut tasks = tokio::task::JoinSet::new();
    let mut active = Vec::new();
    let mut cursor = String::new();
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                match done { Ok(job) => { active.retain(|j|j != &job); }, Err(_) => return }
            }
            _ = tick.tick() => {
                if !session.is_mutually_enrolled() || active.len() >= 4 { continue; }
                let store = service.router.store().clone();
                let remote = remote.clone();
                let Some(clock) = service.driver.as_ref().map(|d|d.clock.clone()) else { return; };
                let Ok(permit) = service.operations.clone().try_acquire_owned() else { continue; };
                let selected = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let mut s = store.lock().map_err(|_|Error::Unavailable)?;
                    let now=clock().ok_or(Error::DeadlineExceeded)?;
                    // Do not take a SQLite writer lock on every idle tick.
                    // Decimal TEXT ordering stays lossless through uint64::MAX.
                    let earliest:Option<String>=s.db.query_row("SELECT local_deadline FROM work_router_items i WHERE terminal IS NULL AND NOT EXISTS(SELECT 1 FROM work_router_retirements r WHERE r.role=i.role AND r.request=i.request) ORDER BY length(local_deadline),local_deadline LIMIT 1",[],|r|r.get(0)).optional()?;
                    if let Some(deadline)=earliest {
                        let deadline=deadline.parse::<u64>().map_err(|_|Error::Invalid)?;
                        if now >= deadline { s.work_router_expire(Some(now))?; }
                    }
                    pending(&s, &remote)
                }).await;
                let Ok(Ok(mut jobs)) = selected else { return; };
                // Denied or backpressured work cannot monopolize the four
                // slots and starve a later independently authorized request.
                let pivot = jobs.partition_point(|j|j.request <= cursor);
                jobs.rotate_left(pivot);
                for job in jobs {
                    if active.len() >= 4 { break; }
                    if active.contains(&job) { continue; }
                    cursor = job.request.clone();
                    active.push(job.clone());
                    let (driver, store, session) = (driver.clone(), service.router.store().clone(), session.clone());
                    tasks.spawn(async move { let _ = driver.dispatch(&store,&session,job.role,&job.request,job.kind).await; job });
                }
            }
        }
    }
}
