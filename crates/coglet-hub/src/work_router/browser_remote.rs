//! Finite device-attested browser custody on the canonical Hub Store.
use super::*;
use coglet_proto::{authority::AuthorityError, transport::Session};
use coglet_runtime::browser_work::BrowserCompletionEvidence;
use coglet_types_current::browser_work::BrowserBinding;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserRemoteSettings {
    household: String,
    origin: WitnessPin,
    executor: WitnessPin,
    binding: BrowserBinding,
    origin_surface: String,
    executor_surface: String,
    origin_wasm_sha256: String,
}

pub(crate) struct BrowserRemote {
    settings: BrowserRemoteSettings,
    lease: Option<Lease>,
}
pub(super) struct Lease {
    pub(super) id: String,
    pub(super) channel_binding: [u8; 32],
    until: Instant,
    pub(super) anchor: (Instant, u64),
    pub(super) epoch: [u64; 2],
    registration: Value,
}

struct DeviceReadiness {
    binding: BrowserBinding,
    registration: Value,
    request: String,
    now: u64,
}
impl browser::Readiness for DeviceReadiness {
    fn request(&self) -> Option<&str> {
        Some(&self.request)
    }
    fn sampled_at(&self) -> u64 {
        self.now
    }
    fn binding(&self) -> &BrowserBinding {
        &self.binding
    }
    fn registration(&self) -> Value {
        self.registration.clone()
    }
}

pub(super) fn exact(value: &Value, keys: &[&str]) -> Result<()> {
    value
        .as_object()
        .filter(|map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
        .map(|_| ())
        .ok_or(Error::Invalid)
}

impl BrowserRemote {
    pub(crate) fn new(settings: BrowserRemoteSettings) -> Result<Self> {
        let o = settings.origin.witness()?;
        let e = settings.executor.witness()?;
        if !settings.binding.valid()
            || o.hub != e.hub
            || o.device != e.device
            || o.target == e.target
            || e.target != settings.binding.browser_executor
            || settings.origin.method != "hub.inbox"
            || settings.executor.method != "hub.inbox"
            || !valid_common("correlation-id", &settings.household)
            || !valid_common("surface-id", &settings.origin_surface)
            || !valid_common("surface-id", &settings.executor_surface)
            || settings.origin_surface == settings.executor_surface
            || !coglet_types_current::browser_work::hex(&settings.origin_wasm_sha256, 64)
        {
            return Err(Error::Denied);
        }
        Ok(Self {
            settings,
            lease: None,
        })
    }

    pub(crate) fn operation(
        &mut self,
        store: &mut Store,
        session: &Session,
        wire: &Value,
        unix: Option<u64>,
    ) -> Result<Value> {
        let s = &self.settings;
        let origin = s.origin.witness()?;
        let executor = s.executor.witness()?;
        if session.peer() != origin.device || session.local() != origin.hub {
            return Err(Error::Denied);
        }
        let channel_binding = session.channel_binding().map_err(|_| Error::Unavailable)?;
        let params = &wire["params"];
        let operation = field(params, "operation")?;
        let body = &params["body"];
        let (role, w, surface, index) = match operation {
            "intent.complete" | "intent.assign.ack" => {
                (WorkRole::Executor, &executor, &s.executor_surface, 1)
            }
            _ => (WorkRole::Origin, &origin, &s.origin_surface, 0),
        };
        if wire["target"] != w.target {
            return Err(Error::Denied);
        }
        if operation == "open" {
            exact(body, &["clock", "registration", "binding", "sources"])?;
            let clock = num(body, "clock")?;
            let registration = &body["registration"];
            exact(
                registration,
                &[
                    "revision",
                    "code_generation",
                    "delegation_generation",
                    "router",
                    "device",
                ],
            )?;
            if self
                .lease
                .as_ref()
                .is_some_and(|old| Instant::now() < old.until)
                || clock == 0
                || registration["code_generation"]
                    .as_u64()
                    .is_none_or(|n| n == 0)
                || !registration["revision"]
                    .as_str()
                    .is_some_and(|r| coglet_types_current::browser_work::hex(r, 64))
                || registration["delegation_generation"] != s.executor.delegation_generation
                || body["binding"] != serde_json::to_value(&s.binding)?
                || body["sources"] != json!([s.origin_surface, s.executor_surface])
            {
                return Err(Error::Denied);
            }
            let now = WorkClock {
                unix_s: unix,
                logical_us: Some(clock),
            };
            store.work_browser_pin_device_pair(
                &s.household,
                &origin,
                &executor,
                &s.binding,
                registration,
                &now,
            )?;
            let mut epochs = [0; 2];
            for (i, role, w, surface) in [
                (0, WorkRole::Origin, &origin, &s.origin_surface),
                (1, WorkRole::Executor, &executor, &s.executor_surface),
            ] {
                let epoch = store
                    .work_adapter_surface_state(surface)?
                    .map_or(0, |v| v.0)
                    .checked_add(1)
                    .ok_or(Error::Full)?;
                store.work_adapter_pin_epoch(&AdapterEpoch {
                    surface: surface.clone(),
                    role,
                    coglet: w.target.clone(),
                    grant_epoch: epoch,
                    expires_us: clock.checked_add(30_000_000).ok_or(Error::Full)?,
                    witness: WitnessPin::of(w),
                })?;
                epochs[i] = epoch;
            }
            let started = Instant::now();
            let id = field(wire, "correlation_id")?.to_owned();
            self.lease = Some(Lease {
                id,
                channel_binding,
                until: started + Duration::from_secs(30),
                anchor: (started, clock),
                epoch: epochs,
                registration: registration.clone(),
            });
            return Ok(json!({"epochs":epochs}));
        }
        if operation == "poll.resolve" {
            return super::browser_poll::resolve(store, body, &channel_binding);
        }
        let Some(lease) = self.lease.as_ref().filter(|lease| {
            channel_binding == lease.channel_binding
                && Instant::now() < lease.until
                && body["owner_lifetime"] == lease.id
        }) else {
            return if operation == "poll.begin" {
                Ok(json!({"refused":body["poll"]}))
            } else {
                Err(Error::Unavailable)
            };
        };
        let projected = lease
            .anchor
            .1
            .checked_add(
                u64::try_from(lease.anchor.0.elapsed().as_micros()).map_err(|_| Error::Full)?,
            )
            .ok_or(Error::Full)?;
        let logical = projected.max(num(body, "clock")?);
        let clock = WorkClock {
            unix_s: unix,
            logical_us: Some(logical),
        };
        let now = AdapterNow {
            adapter_us: Some(logical),
            work: clock,
        };
        let ready = |request: &str| DeviceReadiness {
            binding: s.binding.clone(),
            registration: lease.registration.clone(),
            request: request.into(),
            now: logical,
        };
        if operation == "poll.begin" {
            let request = field(&body["poll"], "request")?;
            // These application errors prove that begin returned before commit.
            return match super::browser_poll::begin(
                store,
                body,
                lease,
                [&origin, &executor],
                [&s.origin_surface, &s.executor_surface],
                clock,
                &ready(request),
            ) {
                Err(
                    Error::Denied
                    | Error::Invalid
                    | Error::DeadlineExceeded
                    | Error::Unavailable
                    | Error::Authority(
                        AuthorityError::PermissionDenied | AuthorityError::InvalidArgument,
                    ),
                ) => Ok(json!({"refused":body["poll"]})),
                other => other,
            };
        }
        let act = &body["act"];
        let action = &act["action"];
        let receipt = &body["receipt"];
        let request = field(
            if operation.ends_with(".ack") {
                &receipt["tuple"]
            } else {
                &action["args"]
            },
            "request",
        )?;
        if operation.ends_with(".ack") {
            exact(body, &["owner_lifetime", "clock", "receipt"])?;
            if receipt["grant_epoch"] != lease.epoch[index] {
                return Err(Error::Denied);
            }
            match role {
                WorkRole::Origin => {
                    exact(
                        receipt,
                        &[
                            "tuple",
                            "request_digest",
                            "request_action",
                            "correlation",
                            "report_sha256",
                            "event_sha256",
                            "source",
                            "grant_epoch",
                            "receiver",
                            "receiver_revision",
                            "receiver_code_generation",
                            "receiver_wasm_sha256",
                            "binding",
                        ],
                    )?;
                    if receipt["receiver_wasm_sha256"] != s.origin_wasm_sha256
                        || receipt["receiver_code_generation"]
                            .as_u64()
                            .is_none_or(|n| n == 0)
                        || !receipt["receiver_revision"]
                            .as_str()
                            .is_some_and(|r| coglet_types_current::browser_work::hex(r, 64))
                    {
                        return Err(Error::Denied);
                    }
                    store.work_browser_ack_report_data(w, receipt, &clock, true)?;
                }
                WorkRole::Executor => {
                    exact(
                        receipt,
                        &[
                            "tuple",
                            "request_digest",
                            "correlation",
                            "event_sha256",
                            "source",
                            "grant_epoch",
                            "registration",
                        ],
                    )?;
                    exact(
                        &receipt["registration"],
                        &[
                            "binding",
                            "revision",
                            "code_generation",
                            "delegation_generation",
                            "history_digest",
                            "router",
                            "device",
                        ],
                    )?;
                    store.work_browser_ack_assignment_data(w, receipt, &clock, true)?;
                }
            };
            return Ok(json!({"ack":digest(receipt)?}));
        }

        if action["capability"] != operation
            || action["coglet"] != w.target
            || act["grant_epoch"] != lease.epoch[index]
        {
            return Err(Error::Denied);
        }
        let (outcome, event) = match operation {
            "intent.request" => {
                exact(body, &["owner_lifetime", "clock", "act"])?;
                if action["args"]["kind"] != "do"
                    || action["args"]["app"] != "browser"
                    || action["args"]["executor"] != executor.target
                {
                    return Err(Error::Denied);
                }
                let result = store.work_adapter_act(surface, w, act, &now)?;
                let event = if result.accepted && !result.replayed {
                    store.work_browser_local_admit(w, request, &clock)?;
                    store.work_router_assign_inner_browser(
                        Some(&executor),
                        request,
                        true,
                        |_| Ok(clock),
                        Some(&mut || Ok(Box::new(ready(request)))),
                    )?;
                    Some(store.work_browser_retain_delivery_for(
                        WorkRole::Executor,
                        &executor,
                        request,
                        &s.executor_surface,
                        lease.epoch[1],
                        &now,
                    )?)
                } else {
                    None
                };
                (result, event)
            }
            "intent.complete" => {
                exact(body, &["owner_lifetime", "clock", "act", "evidence"])?;
                super::browser_poll::require_ack_epoch(&store.db, request, false, lease.epoch[1])?;
                if action["args"]["status"] == "succeeded" {
                    store.retain_remote_browser_evidence(
                        &origin,
                        &executor,
                        request,
                        &body["evidence"],
                        &clock,
                    )?;
                } else if !body["evidence"].is_null() {
                    return Err(Error::Denied);
                }
                let result = store.work_adapter_act_inner(
                    surface,
                    w,
                    act,
                    None,
                    Some(&mut || Ok((now, Box::new(ready(request))))),
                )?;
                let event = if result.accepted
                    && !result.replayed
                    && store.work_browser_pair_report(&origin, request, || {
                        Ok((clock, Box::new(ready(request))))
                    })? {
                    store.work_router_take_report_browser_guarded(
                        &origin,
                        request,
                        true,
                        &clock,
                        |_| Ok(()),
                        Some(&mut || Ok((clock, Box::new(ready(request))))),
                    )?;
                    Some(store.work_browser_retain_delivery_for(
                        WorkRole::Origin,
                        &origin,
                        request,
                        &s.origin_surface,
                        lease.epoch[0],
                        &now,
                    )?)
                } else {
                    None
                };
                (result, event)
            }
            "intent.cancel" => {
                exact(body, &["owner_lifetime", "clock", "act"])?;
                (store.work_adapter_act(surface, w, act, &now)?, None)
            }
            _ => return Err(Error::Denied),
        };
        let id = field(action, "id")?;
        let seq = if outcome.accepted {
            store.work_adapter_outcome_reserve(surface, id)?
        } else {
            None
        };
        // This is an admission outcome, not a delivery acknowledgement. Original
        // request/effect/report delivery is never retried after uncertain entry.
        Ok(json!({"accept":outcome.receipt,"seq":seq,"event":event}))
    }
}

impl Store {
    fn retain_remote_browser_evidence(
        &mut self,
        origin: &Witness,
        executor: &Witness,
        request: &str,
        evidence: &Value,
        now: &WorkClock,
    ) -> Result<()> {
        use super::browser::{agreement::check_completion_evidence, retained_pin};
        let projection =
            BrowserCompletionEvidence::decode(evidence.clone()).map_err(|_| Error::Denied)?;
        let original = self
            .work_adapter_action(&origin.target, request)?
            .filter(|a| a.accepted)
            .ok_or(Error::Denied)?;
        let action = &original.envelope["act"]["action"];
        let args = &action["args"];
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for operation in [&projection.open, &projection.keep] {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_browser_polls WHERE request=?1
                AND kind='effect' AND cursor=?2 AND held=0 AND finished=1)",
                params![request, operation.action_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(Error::Denied);
            }
        }
        let body = json!({"projection":evidence,"tuple":tuple(args)?,"binding":projection.binding,
            "request_digest":projection.request_digest,"revision":projection.revision,
            "code_generation":projection.code_generation,"delegation_generation":projection.delegation_generation});
        let body = serde_json::to_string(&body)?;
        for (role, witness) in [(WorkRole::Origin, origin), (WorkRole::Executor, executor)] {
            let (item, link) = guard_item(&tx, role, request)?;
            check_link_witness(&tx, &link, Some(witness), now.unix_s)?;
            let (binding, registration) = retained_pin(&tx, role, request)?;
            check_completion_evidence(
                args,
                field(action, "correlation_id")?,
                &binding,
                &registration,
                &projection,
            )?;
            if item.digest != projection.request_digest {
                return Err(Error::Denied);
            }
            let old: Option<String> = tx
                .query_row(
                    "SELECT body FROM work_browser_receipts WHERE role=?1 AND request=?2",
                    params![role.as_str(), request],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                if old != body {
                    return Err(Error::Conflict(0));
                }
                continue;
            }
            for operation in [&projection.open, &projection.keep] {
                let hash = digest(&serde_json::to_value(operation)?)?;
                tx.execute(
                    "INSERT OR IGNORE INTO work_browser_operations VALUES(?1,?2,?3,?4)",
                    params![executor.target, operation.action_id, request, hash],
                )?;
                let owner: (String,String) = tx.query_row(
                    "SELECT request,digest FROM work_browser_operations WHERE consumer=?1 AND action=?2",
                    params![executor.target,operation.action_id], |r| Ok((r.get(0)?,r.get(1)?)))?;
                if owner != (request.to_owned(), hash) {
                    return Err(Error::Conflict(0));
                }
            }
            tx.execute(
                "INSERT INTO work_browser_receipts VALUES(?1,?2,?3,?4)",
                params![role.as_str(), request, item.digest, body],
            )?;
            audit(
                &tx,
                json!({"method":"work_browser.joined","request":request,
                "outcome":if item.cancel || item.terminal.is_some() {"audit_only"} else {"retained"}}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Synthetic Store regression for the canonical remote boundary.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kernel;
    use coglet_proto::authority::{Authority, Grant, Scope};
    use coglet_proto::signing;
    use coglet_proto::transport::{ALPN, Role};
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    use std::sync::Arc;

    struct Env {
        _dir: tempfile::TempDir,
        store: Store,
        remote: BrowserRemote,
        hub: iroh::EndpointId,
        device: iroh::EndpointId,
        origin: String,
        executor: String,
    }
    fn grant(coglet: &SecretKey) -> Grant {
        Grant {
            method: "hub.inbox".into(),
            target: Some(format!("coglet:{}", coglet.public())),
            generation: 5,
            expires: u64::MAX,
        }
    }
    fn enroll(
        a: &Authority,
        hub: iroh::EndpointId,
        device: iroh::EndpointId,
        coglet: &SecretKey,
    ) -> (String, WitnessPin) {
        let target = format!("coglet:{}", coglet.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        a.provision_scope(hub, &scope, &grant(coglet)).unwrap();
        let st = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),
            "generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = coglet.sign(&signing::preimage("delegation", &st).unwrap());
        a.accept_delegation(
            hub,
            device,
            &target,
            &json!({"statement":st,"signer":coglet.public().to_string(),
            "signature":hex::encode(sig.to_bytes())}),
            || Some(10),
        )
        .unwrap();
        let pin = WitnessPin {
            hub: hub.to_string(),
            device: device.to_string(),
            target: target.clone(),
            actor: scope.actor,
            ticket: None,
            method: "hub.inbox".into(),
            generation: 5,
            expires: u64::MAX,
            delegation_generation: 4,
        };
        (target, pin)
    }
    impl Env {
        fn new(hub: iroh::EndpointId, device: iroh::EndpointId) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("kernel.db");
            let store = Store::open(&path).unwrap();
            let a = Authority::open(&path).unwrap();
            let (origin_key, executor_key) = (SecretKey::generate(), SecretKey::generate());
            a.open_window(Duration::from_secs(60)).unwrap();
            let invite = a
                .issue_invite(
                    hub,
                    Duration::from_secs(60),
                    vec![grant(&origin_key), grant(&executor_key)],
                )
                .unwrap();
            a.enroll(hub, Some(&invite)).unwrap();
            let (origin, op) = enroll(&a, hub, device, &origin_key);
            let (executor, ep) = enroll(&a, hub, device, &executor_key);
            let surface = |c: char| format!("surface:{}", c.to_string().repeat(64));
            let binding = BrowserBinding {
                role: "browser-work/v1".into(),
                browser_executor: executor.clone(),
                wasm_sha256: "c".repeat(64),
                browser_adapter: surface('d'),
                intent_catalog_sha256: coglet_types_current::browser_work::INTENT_PIN.into(),
                browser_catalog_sha256: coglet_types_current::browser_work::BROWSER_PIN.into(),
                generation: 1,
            };
            let settings = BrowserRemoteSettings {
                household: "7".repeat(32),
                origin: op,
                executor: ep,
                binding,
                origin_surface: surface('e'),
                executor_surface: surface('f'),
                origin_wasm_sha256: "9".repeat(64),
            };
            Self {
                _dir: dir,
                store,
                remote: BrowserRemote::new(settings).unwrap(),
                hub,
                device,
                origin,
                executor,
            }
        }
        fn call(
            &mut self,
            session: &Session,
            target: &str,
            operation: &str,
            body: Value,
        ) -> Result<Value> {
            let wire = json!({"method":"hub.browser_work","target":target,"correlation_id":"a".repeat(32),
                "params":{"operation":operation,"body":body}});
            self.remote
                .operation(&mut self.store, session, &wire, Some(100))
        }
        fn open(&mut self, session: &Session) -> Result<Value> {
            let registration = json!({"revision":"e".repeat(64),"code_generation":1,"delegation_generation":4,
                "router":self.hub.to_string(),"device":self.device.to_string()});
            let settings = &self.remote.settings;
            let body = json!({"clock":1000,"registration":registration,"binding":settings.binding,
                "sources":[settings.origin_surface, settings.executor_surface]});
            self.call(session, &self.origin.clone(), "open", body)
        }
        fn request_act(&self, epoch: u64, executor: &str) -> Value {
            let args = json!({"request":"1".repeat(32),"owner":self.origin,"executor":executor,"turn":"2".repeat(32),
                "call":"3".repeat(32),"epoch":1,"deadline":20_000_000u64,"kind":"do","app":"browser",
                "text":"open https://example.com/"});
            json!({"grant_epoch":epoch,"action":{"coglet":self.origin,"id":args["request"],"capability":"intent.request",
                "args":args,"deadline":10_000_000u64,"correlation_id":"5".repeat(32)}})
        }
    }

    async fn connect(
        hub: &Endpoint,
        device: &Endpoint,
        kernel: &Kernel,
        invite: Option<String>,
    ) -> (Session, Session) {
        let (outgoing, incoming) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(device.connect(hub.addr(), ALPN), async {
                hub.accept().await.unwrap().await.unwrap()
            })
        })
        .await
        .expect("source fixture QUIC connection deadline");
        let remote = Session::new(outgoing.unwrap(), device.id(), Role::Device).unwrap();
        let local = Session::new(incoming, hub.id(), Role::Hub).unwrap();
        let serving = local.clone();
        let kernel = Arc::new(kernel.clone());
        tokio::spawn(async move {
            let _ = serving.serve(kernel).await;
        });
        let reply = remote
            .request(json!({"method":"hub.enroll","target":null,
            "correlation_id":"b".repeat(32),"timeout_ms":5000,
            "params":{"invite":invite,"offer":{"versions":["2.0"]}}}))
            .await
            .unwrap();
        assert_eq!(reply["type"], "reply");
        (local, remote)
    }

    #[tokio::test]
    async fn remote_browser_store_chain_fences_each_poll_and_rejects_wrong_owner_tuple_or_missing_ack()
     {
        let endpoint = || {
            Endpoint::builder(presets::Minimal)
                .alpns(vec![ALPN.to_vec()])
                .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
                .unwrap()
                .bind()
        };
        let hub = endpoint().await.unwrap();
        let device = endpoint().await.unwrap();
        let mut env = Env::new(hub.id(), device.id());
        let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
        let act = env.request_act(1, &env.executor.clone());
        let body = |lifetime: &str| json!({"owner_lifetime":lifetime,"clock":1000,"act":act});
        let o = env.origin.clone();
        // Missing/lost lease is unavailable; nothing is admitted.
        assert!(matches!(
            env.call(&session, &o, "intent.request", body("x")),
            Err(Error::Unavailable)
        ));
        let epochs = env.open(&session).unwrap()["epochs"].clone();
        assert_eq!(epochs, json!([1, 1]));
        // A second concurrent open cannot replace the live lease.
        assert!(matches!(env.open(&session), Err(Error::Denied)));
        let lease = "a".repeat(32);
        // Wrong lifetime (lost link/replaced owner) is unavailable.
        assert!(matches!(
            env.call(&session, &o, "intent.request", body("b")),
            Err(Error::Unavailable)
        ));
        // Executor mismatch (original tuple) and reversed target are denied.
        let wrong = env.request_act(1, &o);
        assert!(
            env.call(
                &session,
                &o,
                "intent.request",
                json!({"owner_lifetime":lease,"clock":1000,"act":wrong})
            )
            .is_err()
        );
        let e = env.executor.clone();
        assert!(matches!(
            env.call(&session, &e, "intent.request", body(&lease)),
            Err(Error::Denied)
        ));
        // Wrong grant epoch (binding replacement) is denied.
        let stale = env.request_act(9, &e);
        assert!(
            env.call(
                &session,
                &o,
                "intent.request",
                json!({"owner_lifetime":lease,"clock":1000,"act":stale})
            )
            .is_err()
        );
        let (reconnected, _new_peer) = connect(&hub, &device, &kernel, None).await;
        assert_ne!(
            session.channel_binding().unwrap(),
            reconnected.channel_binding().unwrap()
        );
        assert!(matches!(
            env.call(&reconnected, &o, "intent.request", body(&lease)),
            Err(Error::Unavailable)
        ));
        let reply = env
            .call(&session, &o, "intent.request", body(&lease))
            .unwrap();
        assert_eq!(reply["accept"]["accepted"], true);
        assert_eq!(reply["event"]["kind"], "intent.assign");
        assert_eq!(reply["event"]["payload"], act["action"]["args"]);
        // No started result: complete before an authenticated assignment ACK is denied.
        let mut report = tuple(&act["action"]["args"]).unwrap();
        report["status"] = json!("succeeded");
        report["summary"] = json!("Opened the requested page.");
        let complete = json!({"grant_epoch":1,"action":{"coglet":e,"id":"6".repeat(32),
            "capability":"intent.complete","args":report,"deadline":10_000_000u64,
            "correlation_id":"7".repeat(32)}});
        assert!(
            env.call(
                &session,
                &e,
                "intent.complete",
                json!({"owner_lifetime":lease,"clock":1000,"act":complete,
            "evidence":null})
            )
            .is_err()
        );
        let args = &act["action"]["args"];
        let event = &reply["event"];
        let receipt = json!({"tuple":tuple(args).unwrap(),"request_digest":digest(args).unwrap(),
            "correlation":event["correlation_id"],"event_sha256":digest(event).unwrap(),
            "source":event["source"],"grant_epoch":1,"registration":{
                "binding":env.remote.settings.binding,"revision":"e".repeat(64),"code_generation":1,
                "delegation_generation":4,"history_digest":"8".repeat(64),
                "router":env.hub.to_string(),"device":env.device.to_string()}});
        let request = args["request"].clone();
        let key = |ordinal| json!({"request":request,"kind":"effect","cursor":"4".repeat(32),"ordinal":ordinal});
        let begin = |ordinal| json!({"owner_lifetime":lease,"clock":1000,"poll":key(ordinal),"digest":digest(args).unwrap()});
        let resolve = |ordinal| json!({"owner_lifetime":lease,"clock":1000,"poll":key(ordinal),"progress":"pending"});
        assert_eq!(
            env.call(&session, &o, "poll.begin", begin(1)).unwrap()["refused"],
            key(1)
        );
        env.call(
            &session,
            &e,
            "intent.assign.ack",
            json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt}),
        )
        .unwrap();
        assert_eq!(
            env.call(&session, &o, "poll.begin", begin(2)).unwrap()["refused"],
            key(2)
        );
        env.call(&session, &o, "poll.begin", begin(1)).unwrap();
        assert_eq!(
            env.call(&session, &o, "poll.begin", begin(1)).unwrap()["refused"],
            key(1)
        );
        assert!(env.call(&session, &o, "poll.resolve", resolve(2)).is_err());
        assert!(
            env.call(&reconnected, &o, "poll.resolve", resolve(1))
                .is_err()
        );
        // Race from a second SQLite connection, including after Store reopen.
        let path = env._dir.path().join("kernel.db");
        let reopened = Store::open(&path).unwrap();
        let cancel = || {
            reopened.db.execute(
                "UPDATE work_router_items SET cancel=1 WHERE request=?1",
                [request.as_str().unwrap()],
            )
        };
        assert!(cancel().is_err());
        let advance = || {
            reopened.db.execute(
                "UPDATE scoped_memory_clock SET high='999999' WHERE id=1",
                [],
            )
        };
        assert!(advance().is_err());
        assert!(
            Authority::open(&path)
                .unwrap()
                .revoke_peer(env.hub)
                .is_err()
        );
        env.call(&session, &o, "poll.resolve", resolve(1)).unwrap();
        reopened
            .db
            .execute("UPDATE scoped_memory_clock SET high=high WHERE id=1", [])
            .unwrap();
        env.call(&session, &o, "poll.begin", begin(2)).unwrap();
        // Lease expiry and process restart preserve the uncertain hold.
        let saved = env.remote.lease.take();
        assert!(env.open(&reconnected).is_err());
        assert!(cancel().is_err());
        let mut done = resolve(2);
        done["progress"] = json!("complete");
        env.call(&session, &o, "poll.resolve", done).unwrap();
        env.remote.lease = saved;

        let mut keep = begin(1);
        keep["poll"]["cursor"] = json!("8".repeat(32));
        let mut wrong = keep.clone();
        wrong["digest"] = json!("0".repeat(64));
        assert_eq!(
            env.call(&session, &o, "poll.begin", wrong).unwrap()["refused"],
            keep["poll"]
        );
        env.call(&session, &o, "poll.begin", keep.clone()).unwrap();
        let mut done = resolve(1);
        done["poll"] = keep["poll"].clone();
        done["progress"] = json!("complete");
        env.call(&session, &o, "poll.resolve", done).unwrap();

        let binding = env.remote.settings.binding.clone();
        let evidence = json!({"request_digest":digest(args).unwrap(),
            "correlation_id":act["action"]["correlation_id"],"binding":binding,"revision":"e".repeat(64),
            "code_generation":1,"delegation_generation":4,
            "open_arguments_sha256":digest(&json!({"url":"https://example.com/",
                "task_label":coglet_types_current::browser_work::TASK_LABEL})).unwrap(),
            "open":{"action_id":"4".repeat(32),"grant_epoch":1},
            "keep":{"action_id":"8".repeat(32),"grant_epoch":1}});
        let (pin, registration) =
            browser::retained_pin(&env.store.db, WorkRole::Executor, request.as_str().unwrap())
                .unwrap();
        let check_evidence = |value| {
            let projection = BrowserCompletionEvidence::decode(value).map_err(|_| Error::Denied)?;
            browser::agreement::check_completion_evidence(
                args,
                act["action"]["correlation_id"].as_str().unwrap(),
                &pin,
                &registration,
                &projection,
            )
        };
        assert!(check_evidence(evidence.clone()).is_ok());
        for (pointer, wrong) in [
            ("/request_digest", json!("b".repeat(64))),
            ("/correlation_id", json!("7".repeat(32))),
            ("/binding/generation", json!(2)),
            ("/revision", json!("f".repeat(64))),
            ("/code_generation", json!(2)),
            ("/delegation_generation", json!(3)),
            ("/open_arguments_sha256", json!("c".repeat(64))),
            ("/keep/grant_epoch", json!(5)),
            ("/keep/action_id", evidence["open"]["action_id"].clone()),
            ("/open", json!([evidence["open"]["action_id"], 1])),
        ] {
            let mut changed = evidence.clone();
            *changed.pointer_mut(pointer).unwrap() = wrong;
            assert!(check_evidence(changed).is_err(), "{pointer}");
        }
        for field in [
            "url",
            "dom",
            "snapshot",
            "tab_id",
            "arguments_sha256",
            "error",
        ] {
            let mut changed = evidence.clone();
            changed["open"][field] = json!("private");
            assert!(check_evidence(changed).is_err(), "{field}");
        }
        let mut complete = complete;
        complete["action"]["args"]["summary"] = json!(coglet_types_current::browser_work::SUMMARY);
        let reply = env
            .call(
                &session,
                &e,
                "intent.complete",
                json!({"owner_lifetime":lease,
            "clock":1000,"act":complete,"evidence":evidence}),
            )
            .unwrap();
        let event = &reply["event"];
        assert_eq!(event["kind"], "intent.report");
        let mut provider = begin(1);
        provider["poll"]["kind"] = json!("provider");
        assert_eq!(
            env.call(&session, &o, "poll.begin", provider.clone())
                .unwrap()["refused"],
            provider["poll"]
        );
        let receipt = json!({"tuple":tuple(&event["payload"]).unwrap(),"request_digest":digest(args).unwrap(),
            "request_action":request,"correlation":event["correlation_id"],"report_sha256":digest(&event["payload"]).unwrap(),
            "event_sha256":digest(event).unwrap(),"source":event["source"],"grant_epoch":1,
            "receiver":o,"receiver_revision":"a".repeat(64),"receiver_code_generation":1,
            "receiver_wasm_sha256":"9".repeat(64),"binding":binding});
        for (field, wrong) in [
            ("source", json!(format!("surface:{}", "f".repeat(64)))),
            ("grant_epoch", json!(4)),
            ("correlation", json!("7".repeat(32))),
            ("event_sha256", json!("b".repeat(64))),
        ] {
            let mut changed = receipt.clone();
            changed[field] = wrong;
            assert!(
                env.call(
                    &session,
                    &o,
                    "intent.report.ack",
                    json!({"owner_lifetime":lease,"clock":1000,"receipt":changed})
                )
                .is_err(),
                "{field}"
            );
        }
        assert!(
            env.call(
                &session,
                &e,
                "intent.assign.ack",
                json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt})
            )
            .is_err()
        );
        env.call(
            &session,
            &o,
            "intent.report.ack",
            json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt}),
        )
        .unwrap();
        env.call(&session, &o, "poll.begin", provider.clone())
            .unwrap();
        assert!(cancel().is_err());
        let mut done = resolve(1);
        done["poll"] = provider["poll"].clone();
        // An acknowledged pre-entry failure quiesces custody but burns the cursor.
        done["progress"] = json!("failed");
        env.call(&session, &o, "poll.resolve", done).unwrap();
        provider["poll"]["ordinal"] = json!(2);
        assert_eq!(
            env.call(&session, &o, "poll.begin", provider.clone())
                .unwrap()["refused"],
            provider["poll"]
        );
        assert_eq!(cancel().unwrap(), 2);
        assert_eq!(advance().unwrap(), 1);
    }
}
