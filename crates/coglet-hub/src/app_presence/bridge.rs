//! Multiplexed request/reply bridge. Connection removal precedes presence removal.
use super::resources::{
    AdapterResource, MAX_RESOURCE_REPLY, planner_prefix, validate_and_filter_catalog,
    validate_resources,
};
use super::{AppPresenceBackend, MatchRule, accounts::Accounts, socket};
use crate::face_presence::FacePresenceSnapshot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::UnixStream,
    sync::{mpsc, oneshot},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    kind: String,
    domain: String,
    device: String,
    match_rules: Vec<MatchRule>,
    #[serde(default)]
    place: Option<super::PlaceDescription>,
    #[serde(default)]
    catalog: Vec<Value>,
    /// An App Bridge: the planner serves this domain's turns and may use its tools.
    #[serde(default)]
    planner: bool,
    #[serde(default)]
    subscribe_presence: bool,
    #[serde(default)]
    docs: Vec<AdapterResource>,
    #[serde(default)]
    skills: Vec<AdapterResource>,
}
fn presence_frame(s: &FacePresenceSnapshot, active_app: &str) -> Value {
    json!({
        "kind": "presence",
        "cogent": s.cogent,
        "attention": s.attention,
        "present": s.present,
        "limit": s.limit,
        "revision": s.revision,
        "face_present": s.face_present,
        "active_app": active_app,
    })
}
struct Peer {
    /// The program that registered, so the Console does not list it a second time.
    pid: Option<i32>,
    generation: u64,
    planner: bool,
    place: Option<super::PlaceDescription>,
    sender: mpsc::Sender<Value>,
    catalog: Vec<Value>,
    docs: Vec<AdapterResource>,
    skills: Vec<AdapterResource>,
    pending: Mutex<BTreeMap<String, mpsc::Sender<Value>>>,
}
/// A connected `planner: true` domain.
pub struct PlannerDomainSnapshot {
    pub domain: String,
    pub prefix: String,
    pub place: Option<super::PlaceDescription>,
    pub catalog: Vec<Value>,
    pub skills: Vec<AdapterResource>,
}
pub struct Bridge {
    backend: Arc<AppPresenceBackend>,
    accounts: Arc<Accounts>,
    media: super::media::Media,
    peers: Mutex<BTreeMap<String, Arc<Peer>>>,
    lifecycle: tokio::sync::Mutex<()>,
    next: std::sync::atomic::AtomicU64,
}
impl Bridge {
    pub(super) fn new(backend: Arc<AppPresenceBackend>, accounts: Arc<Accounts>) -> Arc<Self> {
        Arc::new(Self {
            backend,
            accounts,
            media: super::media::Media::new(
                super::secrets::gemini()
                    .unwrap_or_else(|_| Arc::new(|_| Err("unavailable".into()))),
            ),
            peers: Mutex::new(BTreeMap::new()),
            lifecycle: tokio::sync::Mutex::new(()),
            next: std::sync::atomic::AtomicU64::new(1),
        })
    }
    pub fn catalog(&self) -> Result<Vec<Value>, String> {
        self.domain_catalog("computer")
            .map_err(|_| "Computer disconnected".into())
    }
    pub fn is_planner_domain(&self, domain: &str) -> bool {
        self.peer(domain).is_ok_and(|peer| peer.planner)
    }
    /// The connected App Bridges, ordered by domain.
    pub fn planner_domains(&self) -> Vec<PlannerDomainSnapshot> {
        let peers = self.peers.lock().unwrap();
        peers
            .iter()
            .filter(|(_, peer)| peer.planner)
            .map(|(domain, peer)| PlannerDomainSnapshot {
                domain: domain.clone(),
                prefix: planner_prefix(domain),
                place: peer.place.clone(),
                catalog: peer.catalog.clone(),
                skills: peer.skills.clone(),
            })
            .collect()
    }
    /// A domain's advertisements are reference data, not grants or root instructions.
    pub fn domain_catalog(&self, domain: &str) -> Result<Vec<Value>, String> {
        let mut catalog = self.peer(domain)?.catalog.clone();
        // This runs on the async conversation path: `available` never waits for the broker.
        if catalog
            .iter()
            .any(|e| e["name"].as_str().is_some_and(super::media::handles))
            && !self.media.available()
        {
            catalog.retain(|e| !e["name"].as_str().is_some_and(super::media::handles));
        }
        Ok(catalog)
    }
    pub fn domain_docs(&self, domain: &str) -> Result<Vec<AdapterResource>, String> {
        Ok(self.peer(domain)?.docs.clone())
    }
    pub fn domain_skills(&self, domain: &str) -> Result<Vec<AdapterResource>, String> {
        Ok(self.peer(domain)?.skills.clone())
    }
    fn peer(&self, domain: &str) -> Result<Arc<Peer>, String> {
        self.peers
            .lock()
            .unwrap()
            .get(domain)
            .cloned()
            .ok_or_else(|| format!("{domain} disconnected"))
    }
    /// Fetch one advertised reference package; never install or execute its contents.
    pub async fn read_resource(
        &self,
        domain: &str,
        method: &str,
        id: &str,
    ) -> Result<Value, String> {
        if !matches!(method, "docs.read" | "skills.read") {
            return Err("unsupported resource method".into());
        }
        self.request(
            domain,
            json!({"kind":"tool_call","capability":method,"arguments":{"id":id}}),
        )
        .await?
        .next()
        .await
        .map(|reply| reply["result"].clone())
    }
    /// Whether the app offers this tool now. It stops as soon as the person switches it off.
    fn offers(&self, tool: &str) -> bool {
        self.peers
            .lock()
            .unwrap()
            .get("computer")
            .is_some_and(|p| p.catalog.iter().any(|e| e["name"] == tool))
    }
    /// Reads an account for the planner. The app never sees the answer. Blocks.
    pub fn read_account(&self, tool: &str, args: &Value, in_time: bool) -> Value {
        match (self.offers(tool), in_time) {
            (false, _) => json!({"error": "switched_off"}),
            (true, false) => json!({"error": "deadline_exceeded"}),
            (true, true) => self.accounts.read(tool, args),
        }
    }
    /// Host interception retains the same catalog enablement gate as account reads.
    pub fn make_image(&self, tool: &str, args: &Value, active: impl Fn() -> bool) -> Value {
        if !self.offers(tool) {
            return json!({"error": "switched_off"});
        }
        self.media.run(tool, args, || active() && self.offers(tool))
    }
    /// Whether the app offers Chrome control on its `computer` registration.
    pub fn offers_browser(&self) -> bool {
        self.catalog().is_ok_and(|catalog| {
            catalog.iter().any(|entry| {
                entry["name"]
                    .as_str()
                    .is_some_and(coglet_llm::computer::browser::is_browser)
            })
        })
    }
    /// Best-effort turn cancellation frame over `domains.sock` so the app can abort
    /// in-flight tasks and tear down child process groups for `turn_id`.
    pub async fn send_cancel(&self, domain: &str, turn_id: &str) {
        if let Ok(peer) = self.peer(domain) {
            let _ = peer
                .sender
                .try_send(json!({"kind": "cancel", "turn_id": turn_id}));
        }
    }
    pub async fn request(&self, domain: &str, mut request: Value) -> Result<Reply, String> {
        if !request.is_object() {
            return Err("invalid domain request".into());
        }
        let peer = self.peer(domain)?;
        let resource = match request["capability"].as_str() {
            Some("docs.read") => Some(&peer.docs),
            Some("skills.read") => Some(&peer.skills),
            _ => None,
        };
        if let Some(index) = resource {
            let args = request["arguments"]
                .as_object()
                .ok_or("invalid resource arguments")?;
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("invalid resource id")?;
            if request["kind"] != "tool_call"
                || args.len() != 1
                || !index.iter().any(|r| r.id == id)
            {
                return Err("resource not advertised".into());
            }
        }
        let id = hex::encode(crate::face_presence::random16());
        request["id"] = json!(id);
        let (tx, rx) = mpsc::channel(32);
        peer.pending.lock().unwrap().insert(id.clone(), tx);
        let reply = Reply {
            peer: peer.clone(),
            id,
            rx,
            resource_deadline: resource
                .map(|_| tokio::time::Instant::now() + Duration::from_secs(10)),
        };
        tokio::time::timeout(Duration::from_secs(5), peer.sender.send(request))
            .await
            .map_err(|_| "domain send timed out")?
            .map_err(|_| "domain disconnected")?;
        Ok(reply)
    }
    pub async fn serve(
        self: Arc<Self>,
        socket: socket::DomainSocket,
        mut stop: oneshot::Receiver<()>,
    ) {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _=&mut stop=>break,
                Some(_)=tasks.join_next(),if !tasks.is_empty()=>{},
                stream=socket.accept(),if tasks.len()<32=>match stream {
                    Ok(stream)=>{let this=self.clone();tasks.spawn(async move {let _=this.connection(stream).await;});},
                    Err(_) => {
                        // Listener-level errors (for example temporary file
                        // descriptor pressure) must not tear down the socket.
                        // Back off while still allowing shutdown to win.
                        tokio::select! {
                            _ = &mut stop => break,
                            _ = tokio::time::sleep(Duration::from_millis(50)) => {},
                        }
                    },
                }
            }
        }
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        let names = self
            .peers
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        self.peers.lock().unwrap().clear();
        for name in names {
            let _ = self.backend.disconnect_domain(&name).await;
        }
    }
    async fn connection(&self, mut stream: UnixStream) -> Result<(), String> {
        let raw = tokio::time::timeout(Duration::from_secs(5), socket::read(&mut stream))
            .await
            .map_err(|_| "registration timeout")?
            .map_err(|_| "registration failed")?;
        // The Console asks what is connected. That registers nothing.
        if raw == json!({"kind":"cohort"}) {
            let mut cohort = self.backend.cohort();
            if let Some(domains) = cohort["domains"].as_array_mut() {
                let peers = self.peers.lock().unwrap();
                for domain in domains {
                    let peer = domain["domain"].as_str().and_then(|name| peers.get(name));
                    domain["pid"] = json!(peer.and_then(|peer| peer.pid));
                }
            }
            socket::write(&mut stream, &cohort)
                .await
                .map_err(|_| "cohort write failed")?;
            return Ok(());
        }
        // Settings asks about an account, or to sign in or out. That registers nothing either.
        if raw["kind"] == "account" {
            let accounts = self.accounts.clone();
            let answer = tokio::task::spawn_blocking(move || accounts.settings(&raw))
                .await
                .map_err(|_| "account worker failed")?;
            socket::write(&mut stream, &answer)
                .await
                .map_err(|_| "account write failed")?;
            return Ok(());
        }
        let mut reg: Register = serde_json::from_value(raw).map_err(|_| "invalid registration")?;
        if reg.kind != "register" {
            return Err("invalid registration".into());
        }
        validate_and_filter_catalog(&reg.domain, &mut reg.catalog, reg.planner)?;
        validate_resources(&reg.docs)?;
        validate_resources(&reg.skills)?;
        // Start the nonblocking credential probe without delaying registration.
        if reg
            .catalog
            .iter()
            .any(|cap| cap["name"].as_str().is_some_and(super::media::handles))
        {
            self.media.available();
        }
        let (tx, mut rx) = mpsc::channel(32);
        let peer = Arc::new(Peer {
            generation: self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            sender: tx,
            planner: reg.planner,
            place: reg.place.clone(),
            pid: stream.peer_cred().ok().and_then(|peer| peer.pid()),
            catalog: reg.catalog,
            docs: reg.docs,
            skills: reg.skills,
            pending: Mutex::new(BTreeMap::new()),
        });
        {
            let _lifecycle = self.lifecycle.lock().await;
            if self.peers.lock().unwrap().contains_key(&reg.domain) {
                let _ =
                    socket::write(&mut stream, &json!({"kind":"error","code":"Conflict"})).await;
                return Err("Conflict".into());
            }
            self.backend
                .connect_place(
                    reg.domain.clone(),
                    reg.device.parse().map_err(|_| "invalid device")?,
                    reg.match_rules,
                    reg.place,
                    reg.planner,
                )
                .await
                .map_err(|_| "registration rejected")?;
            self.peers
                .lock()
                .unwrap()
                .insert(reg.domain.clone(), peer.clone());
        }
        let mut presence = self.backend.subscribe_app_presence();
        let result=async {
            socket::write(&mut stream,&json!({"kind":"registered","domain":reg.domain})).await.map_err(|_|"registration failed")?;
            let (mut reader,mut writer)=stream.into_split();
            if reg.subscribe_presence {
                let (snap, active_app) = presence.borrow_and_update().clone();
                socket::write(&mut writer, &presence_frame(&snap, &active_app))
                    .await.map_err(|_| "presence write failed")?;
            }
            let (incoming, mut messages)=mpsc::channel(32);
            // A single persistent reader owns framing: selecting an outbound
            // write must never cancel read_exact half-way through a frame.
            let reader_task=tokio::spawn(async move {
                loop {
                    let value=socket::read(&mut reader).await;
                    let failed=value.is_err();
                    if incoming.send(value).await.is_err() || failed {break;}
                }
            });
            let _reader=AbortOnDrop(reader_task);
            loop {tokio::select! {
                Ok(()) = presence.changed(), if reg.subscribe_presence => {
                    let (snap, active_app) = presence.borrow_and_update().clone();
                    socket::write(&mut writer, &presence_frame(&snap, &active_app))
                        .await.map_err(|_| "presence write failed")?;
                }
                outbound=rx.recv()=>{socket::write(&mut writer,&outbound.ok_or("bridge closed")?).await.map_err(|_|"domain write failed")?;},
                inbound=messages.recv()=>{
                    let value=inbound.ok_or("domain closed")?.map_err(|_|"domain read failed")?;
                    if value["kind"]=="proactive" && value.get("turn_id").is_none_or(Value::is_null) {
                        self.backend.proactive(&reg.domain,value["event"].clone()).await.map_err(|_|"invalid proactive event")?;
                    } else {
                        let id=value["id"].as_str().ok_or("missing response id")?;
                        let sender=peer.pending.lock().unwrap().get(id).cloned();
                        if let Some(sender)=sender {sender.try_send(value).map_err(|_|"domain response overflow")?;}
                    }
                }
            }}
            #[allow(unreachable_code)] Ok::<(),String>(())
        }.await;
        let _lifecycle = self.lifecycle.lock().await;
        let same = self
            .peers
            .lock()
            .unwrap()
            .get(&reg.domain)
            .is_some_and(|p| p.generation == peer.generation);
        if same {
            self.peers.lock().unwrap().remove(&reg.domain);
            peer.pending.lock().unwrap().clear();
            let _ = self.backend.disconnect_domain(&reg.domain).await;
        }
        result
    }
}
struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
pub struct Reply {
    peer: Arc<Peer>,
    id: String,
    rx: mpsc::Receiver<Value>,
    resource_deadline: Option<tokio::time::Instant>,
}
impl Reply {
    pub async fn next(&mut self) -> Result<Value, String> {
        self.next_within(Duration::from_secs(30)).await
    }
    pub async fn next_within(&mut self, limit: Duration) -> Result<Value, String> {
        let limit = self.resource_deadline.map_or(limit, |deadline| {
            limit.min(deadline.saturating_duration_since(tokio::time::Instant::now()))
        });
        let value = tokio::time::timeout(limit, self.rx.recv())
            .await
            .map_err(|_| "domain reply timeout")?
            .ok_or("domain disconnected")?;
        if self.resource_deadline.is_some()
            && (serde_json::to_vec(&value)
                .map_err(|_| "invalid resource reply")?
                .len()
                > MAX_RESOURCE_REPLY
                || value["kind"] != "tool_result"
                || !value["result"].is_object())
        {
            return Err("invalid resource reply".into());
        }
        Ok(value)
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        self.peer.pending.lock().unwrap().remove(&self.id);
    }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
