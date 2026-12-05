//! Test-only neutral-wire bridge. Local commands never enter the ALPN.
//! Reference uses the existing DeviceHandler/WAL; mock is an independent finite
//! observation model, NOT a runtime/engine or a second production receiver.
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    private_ownership::{Commit, Preparation, Terms},
    signing,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire,
};
use coglet_runtime::{
    DeviceConfig, DeviceHandler, ManageLimits, MockEngine, RuntimeService, SurfaceBinding,
    SurfaceSession, TargetPin,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::AsyncWriteExt;
type Error = Box<dyn std::error::Error + Send + Sync>;
const PRIVATE: &str = "/data/private-derived";
const MARKER: &str = "private-wire-observation";
const METHODS: &[&str] = &["manage.read", "hub.status"];
fn target(n: u8) -> String {
    format!("coglet:{}", SecretKey::from_bytes(&[n; 32]).public())
}
fn actor(n: u8) -> String {
    format!("hub:{}", SecretKey::from_bytes(&[n; 32]).public())
}
fn source() -> String {
    format!("surface:{}", SecretKey::from_bytes(&[70; 32]).public())
}
fn setup(target: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(target);
    s["manifest"]["subscriptions"] = json!(["speech.start"]);
    s["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    s["guest_script"]["writes"] = json!({PRIVATE:hex::encode(MARKER)});
    s
}
fn seed(root: &Path, target: &str, proof: &Value) -> Result<(), Error> {
    let wal = root
        .join("wal")
        .join(coglet_runtime::digest(target.as_bytes()))
        .join("state.wal");
    std::fs::create_dir_all(wal.parent().unwrap())?;
    let config = setup(target);
    let mut s = RuntimeService::open(&wal, &config, 128)?;
    let files: BTreeMap<String, String> = config["initial_files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(p, b)| {
            (
                p.strip_prefix("/code/").unwrap().to_owned(),
                b.as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let revision = coglet_proto::manage_patch::code_tree_hash(&files)?;
    let entries: Vec<Value> = files
        .iter()
        .map(|(p, b)| json!({"path":p,"bytes":b}))
        .collect();
    let router = SecretKey::from_bytes(&[2; 32]);
    let mut patch =
        json!({"revision":revision,"generation":1,"files":entries,"signature":"0".repeat(128)});
    let preimage = coglet_proto::manage_patch::Patch::from_value(patch.clone())?
        .preimage(&router.public().to_string(), target)?;
    patch["signature"] = json!(hex::encode(router.sign(&preimage).to_bytes()));
    s.managed_install(
        &json!({"initial":revision,"live_commit":revision,"router":router.public().to_string(),"target":target,"patch":patch,"delegation":proof}),
        &"f".repeat(32),
    )?;
    s.managed_start()?;
    Ok(())
}
fn append(handler: &DeviceHandler, target: &str, seq: u64) -> Result<(), Error> {
    let service = handler.share_service(target).ok_or("missing service")?;
    let mut adapter = SurfaceSession::with_service(
        SurfaceBinding::new(source(), vec![target.into()])?,
        service.clone(),
    )?;
    // Real public adapter admission; no provenance or journal injection. New
    // adapter leases are installed ONLY by this explicit local producer control.
    for (kind, body) in [
        (
            "hello",
            json!({"surface":source(),"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"11".repeat(16)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[{"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic"],"schemas":{"speech.start":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"}}],"correlation_id":"12".repeat(16)}),
        ),
        (
            "grants",
            json!({"epoch":10_000 + seq * 100,"entries":[{"coglet":target,"operations":["speech.start"],"resources":["audio.mic"],"expires":100000000}],"correlation_id":"13".repeat(16)}),
        ),
        (
            "event",
            json!({"source":source(),"seq":seq,"logical_time":1200+seq,"kind":"speech.start","payload":{"utterance":format!("{seq:032x}"),"position_ms":0},"correlation_id":"14".repeat(16)}),
        ),
    ] {
        if adapter.send(
            &coglet_runtime::cbor(&json!({"type":kind,"body":body}))?,
            100,
        ) != 0
        {
            return Err(format!("adapter rejected {kind}").into());
        }
    }
    let s = setup(target);
    let mut inputs = s["inputs"].clone();
    inputs["logical_time"] = json!(1300);
    let record = service
        .lock()
        .unwrap()
        .run_next(&inputs, &mut MockEngine::new(s["guest_script"].clone()))?
        .ok_or("no committed step")?;
    if !record["journal"]["events"].as_array().is_some_and(|es| {
        es.iter()
            .any(|e| e["source"] == source() && e["kind"] == "speech.start")
    }) {
        return Err("missing actual speech admission".into());
    }
    Ok(())
}
struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert_eq!(r["method"], "hub.enroll");
            json!({"type":"reply","correlation_id":r["correlation_id"],"result":{"selection":{"version":"2.0"},"hub":ctx.local.to_string(),"device":ctx.peer.to_string()}})
        })
    }
}
// This test-only mock retains its finite observation model in its own fixture
// file. It imports no runtime policy/classification implementation. Authority
// remains the same frozen shared authority contract, like the existing mock.
#[derive(Clone)]
struct ObservationMock {
    authority: Authority,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    path: PathBuf,
    state: Arc<Mutex<Value>>,
}
impl ObservationMock {
    fn open(
        authority: Authority,
        hub: iroh::EndpointId,
        device: iroh::EndpointId,
        path: PathBuf,
    ) -> Result<Self, Error> {
        let state = if path.exists() {
            serde_json::from_slice(&std::fs::read(&path)?)?
        } else {
            json!({"owner":target(10),"epoch":1,"fenced":false,"actors":[],"history":{}})
        };
        let m = Self {
            authority,
            hub,
            device,
            path,
            state: Arc::new(Mutex::new(state)),
        };
        m.persist()?;
        Ok(m)
    }
    fn persist(&self) -> Result<(), Error> {
        std::fs::write(
            &self.path,
            serde_json::to_vec(&*self.state.lock().unwrap())?,
        )?;
        Ok(())
    }
    fn change(&self, f: impl FnOnce(&mut Value)) -> Result<(), Error> {
        f(&mut self.state.lock().unwrap());
        self.persist()
    }
    fn observe(&self, ctx: &RequestContext, r: &Value) -> Result<Value, &'static str> {
        if ctx.peer != self.hub || ctx.local != self.device {
            return Err("permission_denied");
        }
        let t = r["target"].as_str().ok_or("permission_denied")?;
        let method = r["method"].as_str().ok_or("permission_denied")?;
        if !METHODS.contains(&method) || ![target(10), target(11)].contains(&t.to_owned()) {
            return Err("permission_denied");
        }
        let a = r["context"]["actor"].as_str().ok_or("permission_denied")?;
        let scope = Scope {
            actor: a.into(),
            ticket: r["context"]["ticket"].as_str().map(str::to_owned),
        };
        let grant = Grant {
            method: method.into(),
            target: Some(t.into()),
            expires: 0,
            generation: 7,
        };
        self.authority.runtime_boundary(self.hub,self.device,t,&scope,&grant,9,None,||Some(10),|_,gate|{
            gate()?;
            let s=self.state.lock().unwrap();
            if s["fenced"]!=false || s["owner"]!=t || !s["actors"].as_array().is_some_and(|v|v.contains(&json!(a))) { return Err("permission_denied".into()); }
            let result=if method=="manage.read" {
                let entry=&s["history"][t];
                if r["params"]["path"]!=PRIVATE || !entry["epochs"].as_array().is_some_and(|es| !es.is_empty() && es.iter().all(|ep| ep == &s["epoch"])) { return Err("permission_denied".into()); }
                let offset=r["params"]["offset"].as_u64().ok_or("permission_denied")? as usize;
                let limit=r["params"]["limit"].as_u64().ok_or("permission_denied")? as usize;
                if offset>MARKER.len(){return Err("permission_denied".into());}
                let end=offset.saturating_add(limit).min(MARKER.len());
                json!({"text":&MARKER[offset..end],"eof":end==MARKER.len(),"step":0,"next_offset":end,"snapshot_hash":"a".repeat(64)})
            } else {
                // A historical current-state projection is private too.
                if !s["history"][t]["epochs"].as_array().is_some_and(|es| !es.is_empty() && es.iter().all(|ep| ep == &s["epoch"])) {return Err("permission_denied".into());}
                json!({"state":"running","live_tree":"a".repeat(64),"generation":1,"step":0,"pending":0,"error":null})
            };
            gate()?;Ok(result)
        }).map_err(|_|"permission_denied")
    }
}
impl OperationHandler for ObservationMock {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let this = self.clone();
            let original = r.clone();
            let result = tokio::task::spawn_blocking(move || this.observe(&ctx, &original)).await;
            match result {
                Ok(Ok(v)) => {
                    json!({"type":"reply","correlation_id":r["correlation_id"],"result":v})
                }
                _ => {
                    json!({"type":"error","correlation_id":r["correlation_id"],"error":{"code":"permission_denied","message":"permission_denied","retryable":false}})
                }
            }
        })
    }
}
#[tokio::main]
async fn main() -> Result<(), Error> {
    let kind = std::env::args()
        .nth(1)
        .ok_or("reference or mock required")?;
    if !["reference", "mock"].contains(&kind.as_str()) {
        return Err("unknown implementation".into());
    }
    let root = tempfile::tempdir()?;
    let hub_key = SecretKey::from_bytes(&[2; 32]);
    let device_key = SecretKey::from_bytes(&[3; 32]);
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .secret_key(hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .secret_key(device_key.clone())
        .bind()
        .await?;
    let authority_path = root.path().join("authority.db");
    let authority = Authority::open(&authority_path)?;
    authority.open_window(Duration::from_secs(30))?;
    let grants: Vec<_> = [target(10), target(11)]
        .iter()
        .flat_map(|t| {
            METHODS.iter().map(|m| Grant {
                method: (*m).into(),
                target: Some(t.clone()),
                expires: 1000,
                generation: 7,
            })
        })
        .collect();
    let invite = authority.issue_invite(hub.id(), Duration::from_secs(30), grants.clone())?;
    authority.enroll(hub.id(), Some(&invite))?;
    for n in [20, 21, 22, 23] {
        for g in &grants {
            authority.provision_scope(
                hub.id(),
                &Scope {
                    actor: actor(n),
                    ticket: None,
                },
                g,
            )?;
        }
    }
    for n in [10, 11] {
        let key = SecretKey::from_bytes(&[n; 32]);
        let t = target(n);
        let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":t,"generation":9,"expires":1000,"methods":METHODS});
        let proof = json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(key.sign(&signing::preimage("delegation",&statement)?).to_bytes())});
        authority.accept_delegation(hub.id(), device.id(), &t, &proof, || Some(10))?;
        if kind == "reference" {
            seed(root.path(), &t, &proof)?;
        }
    }
    let pin = TargetPin {
        contract_profile: Default::default(),
        gateway_origin: None,
        trusted_extension_catalog: None,
        trusted_extension_catalogs: None,
        trace_archive: None,
        manage: ManageLimits {
            read_paths: vec!["/data/".into()],
            write_paths: vec![],
        },
        grant_generation: 7,
        delegation_generation: 9,
        native_schedule: None,
    };
    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: root.path().join("wal"),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":target(10),"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(target(10), pin.clone()), (target(11), pin)]),
        adapter: None,
        profile: None,
    };
    let open_reference = || {
        DeviceHandler::new(
            config.clone(),
            Authority::open(&authority_path).unwrap(),
            root.path().join("no-validator"),
            Arc::new(|| Some(10)),
        )
        .map(Arc::new)
    };
    let mut reference = if kind == "reference" {
        Some(open_reference()?)
    } else {
        None
    };
    if let Some(h) = &reference {
        h.provision_private_owner(
            &target(10),
            &source(),
            vec!["speech.start".into()],
            Default::default(),
        )
        .await?;
        h.provision_private_observer(&target(11), &source(), 1)
            .await?;
    }
    let mut mock = if kind == "mock" {
        Some(Arc::new(ObservationMock::open(
            authority.clone(),
            hub.id(),
            device.id(),
            root.path().join("mock-observations.json"),
        )?))
    } else {
        None
    };
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let dc = device.connect(hub.addr(), ALPN).await?;
    let hs = Session::with_clock(accepted.await?, hub.id(), Role::Hub, Arc::new(|| Some(10)))?;
    let ds = Session::with_clock(dc, device.id(), Role::Device, Arc::new(|| Some(10)))?;
    let ht = tokio::spawn(hs.clone().serve(Arc::new(Enrollment)));
    let handler: Arc<dyn OperationHandler> = if let Some(h) = &reference {
        h.clone()
    } else {
        mock.as_ref().unwrap().clone()
    };
    let mut dt = tokio::spawn(ds.clone().serve(handler));
    let e=ds.request(json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000})).await?;
    if e["result"]["selection"]["version"] != "2.0" {
        return Err("enrollment failed".into());
    }
    // Local fixture configuration and control are carried only over process
    // stdin. `request` values alone cross the encrypted current hub protocol.
    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    wire::write_frame(&mut output,&json!({"ready":true,"a":target(10),"b":target(11),"owner_actor":actor(20),"foreign_actor":actor(21),"second_unbound_actor":actor(22),"third_unbound_actor":actor(23),"ungranted_actor":actor(24)})).await?;
    output.flush().await?;
    let mut epoch = 1;
    let mut owner = target(10);
    let mut pending: Option<Commit> = None;
    loop {
        let c = wire::read_frame(&mut input).await?;
        if c == json!({"quit":true}) {
            break;
        }
        let reply = if let Some(r) = c.get("request") {
            hs.request(r.clone()).await?
        } else if let Some(bind) = c.get("bind") {
            let t = bind["target"].as_str().ok_or("target")?;
            let a = bind["actor"].as_str().ok_or("actor")?;
            let ep = bind["epoch"].as_u64().ok_or("epoch")?;
            let ok = if let Some(h) = &reference {
                h.bind_private_actor(t, &source(), ep, a).await.is_ok()
            } else {
                let m = mock.as_ref().unwrap();
                let valid = {
                    let s = m.state.lock().unwrap();
                    s["fenced"] == false && s["owner"] == t && s["epoch"] == ep
                };
                if valid {
                    m.change(|s| {
                        let v = s["actors"].as_array_mut().unwrap();
                        if !v.contains(&json!(a)) {
                            v.push(json!(a));
                        }
                    })?;
                }
                valid
            };
            json!({"bound":ok})
        } else if let Some(a) = c.get("revoke").and_then(Value::as_str) {
            if let Some(h) = &reference {
                h.unbind_private_actor(&owner, &source(), a).await?;
            } else {
                mock.as_ref()
                    .unwrap()
                    .change(|s| s["actors"].as_array_mut().unwrap().retain(|v| v != a))?;
            }
            json!({"revoked":true})
        } else if c == json!({"append":true}) {
            if let Some(h) = &reference {
                append(h, &owner, epoch)?;
            } else {
                mock.as_ref().unwrap().change(|s| {
                    // A successor observes its retained earlier inputs. A
                    // return to the same target cannot erase that epoch.
                    let mut epochs = s["history"][&owner]["epochs"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    if !epochs.contains(&json!(epoch)) {
                        epochs.push(json!(epoch));
                    }
                    s["history"][&owner] = json!({"epochs":epochs});
                })?;
            }
            json!({"appended":true})
        } else if c == json!({"prepare":true}) {
            if pending.is_some() {
                return Err("already pending".into());
            }
            let next = if owner == target(10) {
                target(11)
            } else {
                target(10)
            };
            let preparation = Preparation::sign(
                Terms {
                    router: hub.id().to_string(),
                    source: source(),
                    transfer_id: format!("{:032x}", epoch + 100),
                    old_coglet: owner.clone(),
                    new_coglet: next,
                    old_runtime: device.id().to_string(),
                    new_runtime: device.id().to_string(),
                    old_delegation_generation: 9,
                    new_delegation_generation: 9,
                    old_epoch: epoch,
                    new_epoch: epoch + 1,
                    event_kinds: vec!["speech.start".into()],
                },
                &hub_key,
            )?;
            if let Some(h) = &reference {
                h.pin_private_transfer(&preparation).await?;
                let ack = h
                    .prepare_private_transfer(&preparation, &device_key)
                    .await?;
                pending = Some(Commit::sign(&preparation, &[ack], &hub_key)?);
            } else {
                mock.as_ref().unwrap().change(|s| {
                    s["fenced"] = json!(true);
                    s["actors"] = json!([]);
                })?;
            }
            json!({"prepared":true})
        } else if c == json!({"commit":true}) {
            if let Some(h) = &reference {
                h.commit_private_transfer(pending.as_ref().ok_or("no preparation")?)
                    .await?;
                pending = None;
            } else if mock.as_ref().unwrap().state.lock().unwrap()["fenced"] != true {
                return Err("no preparation".into());
            }
            owner = if owner == target(10) {
                target(11)
            } else {
                target(10)
            };
            epoch += 1;
            if let Some(m) = &mock {
                m.change(|s| {
                    s["owner"] = json!(owner);
                    s["epoch"] = json!(epoch);
                    s["fenced"] = json!(false);
                    s["actors"] = json!([]);
                })?;
            }
            json!({"committed":true})
        } else if c == json!({"reopen":true}) {
            dt.abort();
            let _ = (&mut dt).await;
            drop(reference.take());
            drop(mock.take());
            let handler: Arc<dyn OperationHandler> = if kind == "reference" {
                let h = open_reference()?;
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        match h.private_status(&owner, &source()).await {
                            Ok(Some(_)) => break,
                            Err(e) if e.starts_with("WAL already owned:") => {
                                tokio::task::yield_now().await
                            }
                            other => panic!("reopen: {other:?}"),
                        }
                    }
                })
                .await?;
                reference = Some(h.clone());
                h
            } else {
                let m = Arc::new(ObservationMock::open(
                    Authority::open(&authority_path)?,
                    hub.id(),
                    device.id(),
                    root.path().join("mock-observations.json"),
                )?);
                mock = Some(m.clone());
                m
            };
            dt = tokio::spawn(ds.clone().serve(handler));
            json!({"reopened":true})
        } else {
            return Err("unknown local control".into());
        };
        wire::write_frame(&mut output, &reply).await?;
        output.flush().await?;
    }
    dt.abort();
    ht.abort();
    let _ = dt.await;
    let _ = ht.await;
    hub.close().await;
    device.close().await;
    Ok(())
}
