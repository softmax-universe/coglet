//! Client sender uses the same Kernel State, shared Authority and bounded
//! dispatch fence as actions/sagas; there is no second authority or transport.
use super::*;
use crate::operator::{
    PeerIdentity,
    service::{
        SenderPolicy,
        sender::{context, method_allowed},
    },
};
use coglet_proto::{authority::Scope, transport::Session};

pub(super) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS client_sender_policy(uid INTEGER PRIMARY KEY,digest TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS client_deliveries(target TEXT NOT NULL,id TEXT NOT NULL,uid INTEGER NOT NULL,request TEXT NOT NULL,intent TEXT NOT NULL,attempted INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(target,id));")?;
    Ok(())
}
fn intent(request: &Value) -> Result<String> {
    let mut v = request.clone();
    v.as_object_mut()
        .ok_or(Error::Invalid)?
        .remove("timeout_ms");
    Ok(serde_json::to_string(&v)?)
}
impl State {
    fn client_authority(
        &self,
        uid: u32,
        policy: &SenderPolicy,
        request: &Value,
        peer: EndpointId,
    ) -> Result<()> {
        if uid != policy.uid
            || !valid("hub-request", request)
            || !request["method"].as_str().is_some_and(method_allowed)
        {
            return Err(Error::Invalid);
        }
        let method = request["method"].as_str().ok_or(Error::Invalid)?;
        let target = request["target"].as_str().ok_or(Error::Invalid)?;
        let m = policy.mapping(request)?;
        if m.device != peer.to_string() || !m.methods.iter().any(|v| v == method) {
            return Err(Error::Denied);
        }
        let active: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM client_sender_policy WHERE uid=?1 AND digest=?2)",
            params![uid, policy.digest()],
            |r| r.get(0),
        )?;
        if !active {
            return Err(Error::Denied);
        }
        match method {
            "manage.write"
                if !m
                    .write_paths
                    .iter()
                    .any(|v| request["params"]["path"] == *v) =>
            {
                return Err(Error::Denied);
            }
            "hub.inbox"
                if !m
                    .inbox_senders
                    .iter()
                    .any(|v| request["params"]["message"]["sender"] == *v)
                    || request["params"]["message"]["sender"]
                        != request["params"]["message"]["event"]["source"] =>
            {
                return Err(Error::Denied);
            }
            _ => {}
        }
        let c = context(request);
        let scope = Scope {
            actor: c["actor"].as_str().ok_or(Error::Invalid)?.into(),
            ticket: c["ticket"].as_str().map(str::to_owned),
        };
        let ended: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM ended_tickets WHERE actor=?1 AND ticket=?2)",
            params![scope.actor, scope.ticket],
            |r| r.get(0),
        )?;
        if ended {
            return Err(Error::Denied);
        }
        let r = self.authorize(peer, target, method)?;
        let now = (self.clock)().ok_or(Error::Denied)?;
        if now >= m.max_expires_unix_s {
            return Err(Error::Denied);
        }
        self.authority.authorize_scope(
            peer,
            &scope,
            &Grant {
                method: method.into(),
                target: Some(target.into()),
                expires: 0,
                generation: r.grant_generation,
            },
            Some(now),
        )?;
        if matches!(method, "hub.receipt" | "hub.cancel") {
            let id = request["params"]["operation_id"]
                .as_str()
                .ok_or(Error::Invalid)?;
            let original: Option<(u32, String)> = self
                .store
                .db
                .query_row(
                    "SELECT uid,request FROM client_deliveries WHERE target=?1 AND id=?2",
                    params![target, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (owner, text) = original.ok_or(Error::Denied)?;
            let original: Value = serde_json::from_str(&text)?;
            // Never let receipt/control rows form chains or borrow a foreign scope.
            if owner != uid
                || context(&original) != c
                || matches!(
                    original["method"].as_str(),
                    Some("hub.receipt" | "hub.cancel")
                )
            {
                return Err(Error::Denied);
            }
            self.client_authority(uid, policy, &original, peer)?;
        }
        Ok(())
    }
}
impl Kernel {
    /// Trusted service-owner provisioning; never a wire method. Independently
    /// intersects existing enrollment/delegation rather than creating peer grants.
    pub(crate) async fn provision_sender_policy(&self, policy: Arc<SenderPolicy>) -> Result<()> {
        policy.validate()?;
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            let now = (s.clock)().ok_or(Error::Denied)?;
            for m in &policy.mappings {
                let peer: EndpointId = m.device.parse().map_err(|_| Error::Invalid)?;
                let r = s.registration(&m.target)?;
                if r.device != m.device { return Err(Error::Denied); }
                let scope = Scope { actor:m.actor.clone(),ticket:m.ticket.clone() };
                for method in &m.methods {
                    let grant = Grant { method:method.clone(),target:Some(m.target.clone()),expires:m.max_expires_unix_s,generation:r.grant_generation };
                    if s.authority.provision_scope_at(peer,&scope,&grant,Some(now)).is_err() {
                        s.authority.authorize_scope(peer,&scope,&grant,Some(now))?;
                    }
                }
            }
            let tx = s.store.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute("INSERT INTO client_sender_policy VALUES(?1,?2) ON CONFLICT(uid) DO UPDATE SET digest=excluded.digest",params![policy.uid,policy.digest()])?;
            audit(&tx,json!({"method":"operator.sender.configure","uid":policy.uid,"digest":policy.digest()}))?;
            tx.commit()?;
            changed.send_modify(|v| *v = v.wrapping_add(1));
            Ok(())
        }).await
    }
    pub(crate) async fn send_client(
        &self,
        peer: PeerIdentity,
        request: Value,
        policy: Arc<SenderPolicy>,
        session: Session,
    ) -> Result<Value> {
        // Reserve before durable attempted marking, exactly as action dispatch.
        // Preserve the transport's reserved control lane at sender admission too.
        // Do not borrow `control`: it is reserved for local teardown, never I/O.
        let capacity = if matches!(
            request["method"].as_str(),
            Some("hub.cancel" | "hub.receipt")
        ) {
            &self.control_dispatch
        } else {
            &self.dispatch
        };
        let permit = capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Full)?;
        let target = request["target"].as_str().ok_or(Error::Invalid)?.to_owned();
        let id = request["correlation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let key = (target.clone(), id.clone());
        {
            let mut fence = self.boundary.lock().map_err(|_| Error::Denied)?;
            if !fence.active.insert(key.clone()) {
                return Err(Error::Full);
            }
        }
        let _active = actions::ActiveDispatch {
            boundary: self.boundary.clone(),
            key,
        };
        let outgoing = request.clone();
        let p = policy.clone();
        let device = session.peer();
        let attempted = self.work(move |s| {
            s.client_authority(peer.uid,&p,&request,device)?;
            let original: Option<(u32,String,bool)> = s.store.db.query_row("SELECT uid,intent,attempted FROM client_deliveries WHERE target=?1 AND id=?2",params![target,id],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
            let digest = intent(&request)?;
            if let Some((owner, old, attempted)) = original {
                if owner != peer.uid || old != digest { return Err(Error::Conflict(0)); }
                return Ok(attempted);
            }
            // Receipt is lookup-only; do not consume permanent mutation capacity.
            if request["method"] == "hub.receipt" { return Ok(false); }
            let tx = s.store.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let count: i64 = tx.query_row("SELECT count(*) FROM client_deliveries",[],|r| r.get(0))?;
            if count >= 4096 { return Err(Error::Full); }
            tx.execute("INSERT INTO client_deliveries(target,id,uid,request,intent,attempted) VALUES(?1,?2,?3,?4,?5,1)",params![target,id,peer.uid,serde_json::to_string(&request)?,digest])?;
            let c = context(&request);
            audit(&tx,json!({"method":request["method"],"operation_id":id,"target":target,"actor":c["actor"],"ticket":c["ticket"],"outcome":"attempted"}))?;
            tx.commit()?;
            Ok(false)
        }).await?;
        let mut request = outgoing.clone();
        // An ambiguous or repeated original is NEVER replayed. Reconcile only
        // that original mutation, with its unchanged actor/ticket and target.
        if attempted {
            if outgoing["method"] == "hub.cancel" {
                // A cancellation itself is a control receipt, not a new effect.
                // Observe the referenced original; never manufacture cancelled.
                request = json!({"method":"hub.receipt","target":outgoing["target"],"correlation_id":outgoing["correlation_id"],"timeout_ms":outgoing["timeout_ms"],"params":outgoing["params"],"context":context(&outgoing)});
            } else {
                request = json!({"method":"hub.receipt","target":outgoing["target"],"correlation_id":outgoing["correlation_id"],"timeout_ms":outgoing["timeout_ms"],"params":{"operation_id":outgoing["correlation_id"]},"context":context(&outgoing)});
            }
        }
        self.client_request_fenced(session, request, outgoing, peer.uid, policy, permit)
            .await
    }
    async fn client_request_fenced(
        &self,
        session: Session,
        request: Value,
        original: Value,
        uid: u32,
        policy: Arc<SenderPolicy>,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<Value> {
        struct Cancel(tokio::sync::watch::Sender<bool>);
        impl Drop for Cancel {
            fn drop(&mut self) {
                self.0.send_replace(true);
            }
        }
        let (cancel, mut cancelled) = tokio::sync::watch::channel(false);
        let _cancel = Cancel(cancel);
        let state = self.state.clone();
        let boundary = self.boundary.clone();
        let mut changed = self.changed.subscribe();
        let runtime = tokio::runtime::Handle::current();
        // As in saga_send, the permit outlives the actual transport future even
        // when the asynchronous caller is abandoned during a blocking check.
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            runtime.block_on(async move {
                let cancel_view = cancelled.clone();
                let wire = request.clone();
                let mut sending = Box::pin(session.request(request));
                loop {
                    let guarded = std::future::poll_fn(|cx| {
                        let s = state.lock().map_err(|_| Error::Denied)?;
                        let fence = boundary.lock().map_err(|_| Error::Denied)?;
                        if *cancel_view.borrow() || fence.revoked.contains(&session.peer()) {
                            return std::task::Poll::Ready(Err(Error::Denied));
                        }
                        s.client_authority(uid, &policy, &original, session.peer())?;
                        // Automatic recovery still needs its own receipt grant.
                        s.client_authority(uid, &policy, &wire, session.peer())?;
                        sending.as_mut().poll(cx).map(|v| {
                            let reply = v.map_err(|_| Error::Denied)?;
                            if reply["type"] == "reply" {
                                let expected = if matches!(
                                    wire["method"].as_str(),
                                    Some("hub.receipt" | "hub.cancel")
                                ) {
                                    &wire["params"]["operation_id"]
                                } else {
                                    &wire["correlation_id"]
                                };
                                let actual = if wire["method"] == "manage.step" {
                                    &reply["result"]["receipt"]["operation_id"]
                                } else {
                                    &reply["result"]["operation_id"]
                                };
                                if actual != expected {
                                    return Err(Error::Invalid);
                                }
                            }
                            Ok(reply)
                        })
                    });
                    tokio::select! { biased;
                        _=cancelled.changed()=>return Err(Error::Denied),
                        _=changed.changed()=>continue,
                        result=guarded=>return result,
                        _=tokio::time::sleep(Duration::from_millis(25))=>continue,
                    }
                }
            })
        })
        .await
        .map_err(|_| Error::Denied)?
    }
}
