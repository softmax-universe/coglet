use super::*;
#[path = "work_correlation_receiver.rs"]
mod correlation_receiver;
#[path = "work_request_correlation_tests.rs"]
mod correlation_tests;
#[path = "work_clock_native_tests.rs"]
mod native_tests;
#[path = "work_clock_peer_tests.rs"]
mod peer_tests;
use crate::{
    memory_boundary::Witness,
    peering::{AuthorityLayer, OriginBinding, PeerRoutePin},
    work_router::{AdapterEpoch, AdapterNow, WorkClock},
};
use coglet_proto::signing;
use iroh::SecretKey;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    authority: Authority,
    witness: Witness,
    link: WorkLink,
    action: Value,
    local: EndpointId,
    peer: EndpointId,
    local_key: SecretKey,
    peer_key: SecretKey,
    pin: String,
}
impl Fixture {
    fn new() -> Self {
        Self::new_at(1000)
    }
    fn new_at(origin: u64) -> Self {
        Self::new_with_lifetime(origin, 5_000_000)
    }
    fn new_with_lifetime(origin: u64, lifetime: u64) -> Self {
        Self::with_route(origin, lifetime, true)
    }
    fn with_route(origin: u64, lifetime: u64, dispatch: bool) -> Self {
        Self::with_kind(origin, lifetime, dispatch, "ask")
    }
    fn with_kind(origin: u64, lifetime: u64, dispatch: bool, kind: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let mut store = Store::open(&path).unwrap();
        let authority = Authority::open(&path).unwrap();
        let (local_key, peer_key) = (SecretKey::generate(), SecretKey::generate());
        let (local, peer, device, key) = (
            local_key.public(),
            peer_key.public(),
            SecretKey::generate().public(),
            SecretKey::generate(),
        );
        let coglet = format!("coglet:{}", key.public());
        let scope = Scope {
            actor: format!("hub:{local}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(coglet.clone()),
            generation: 5,
            expires: u64::MAX,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(local, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(local, Some(&invite)).unwrap();
        authority.provision_scope(local, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":coglet,"hub":local.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(local,device,&coglet,&json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
        let w = Witness {
            hub: local,
            device,
            target: coglet.clone(),
            scope,
            grant,
            delegation_generation: 4,
        };
        let link = WorkLink {
            role: WorkRole::Origin,
            household: "7".repeat(32),
            local_router: format!("hub:{local}"),
            remote_router: format!("hub:{peer}"),
            origin: coglet.clone(),
            owner: format!("coglet:{}", "0b".repeat(32)),
            executor: format!("coglet:{}", SecretKey::from_bytes(&[12; 32]).public()),
            send_actor: "a1".repeat(32),
            send_ticket: None,
            recv_actor: "b2".repeat(32),
            recv_ticket: None,
            private: None,
            clock_offset: 0,
            witness: WitnessPin::of(&w),
        };
        store.work_router_pin_link(&link).unwrap();
        store
            .peering_pin_link(&PeerLinkPin {
                household: link.household.clone(),
                local_router: link.local_router.clone(),
                remote_router: link.remote_router.clone(),
                attending: link.local_router.clone(),
            })
            .unwrap();
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: link.remote_router.clone(),
                receiver: link.local_router.clone(),
                origin: link.executor.clone(),
                target: coglet.clone(),
                capability: "intent.report".into(),
            })
            .unwrap();
        store
            .peering_pin_origin_binding(&OriginBinding {
                sender: link.remote_router.clone(),
                origin: link.executor.clone(),
                actor: link.recv_actor.clone(),
                ticket: None,
            })
            .unwrap();
        for layer in AuthorityLayer::ALL {
            store
                .peering_set_layer_grant(layer, "intent.report", true)
                .unwrap();
        }
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: link.local_router.clone(),
                receiver: link.remote_router.clone(),
                origin: coglet.clone(),
                target: link.executor.clone(),
                capability: "intent.request".into(),
            })
            .unwrap();
        store
            .peering_set_layer_grant(AuthorityLayer::SendingPolicy, "intent.request", true)
            .unwrap();
        let surface = format!("surface:{}", "ab".repeat(32));
        store
            .work_adapter_pin_epoch(&AdapterEpoch {
                surface: surface.clone(),
                role: WorkRole::Origin,
                coglet: coglet.clone(),
                grant_epoch: 1,
                expires_us: 10_000_000,
                witness: WitnessPin::of(&w),
            })
            .unwrap();
        let request = json!({"request":"5".repeat(32),"owner":link.owner,"executor":link.executor,"turn":"1".repeat(32),"call":"5".repeat(32),"epoch":1,"deadline":origin + lifetime,"kind":kind,"text":"synthetic relay test"});
        let action = json!({"grant_epoch":1,"action":{"coglet":coglet,"id":"5".repeat(32),"capability":"intent.request","args":request,"deadline":1_000_000,"correlation_id":"8".repeat(32)}});
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let out = store
            .work_adapter_act(
                &surface,
                &w,
                &action,
                &AdapterNow {
                    adapter_us: Some(1000),
                    work: WorkClock {
                        unix_s: Some(now),
                        logical_us: Some(100),
                    },
                },
            )
            .unwrap();
        assert!(out.accepted);
        if dispatch {
            let outbound = store
                .work_router_begin_dispatch(
                    WorkRole::Origin,
                    &"5".repeat(32),
                    crate::work_router::MsgKind::Request,
                    true,
                    Some(0),
                    true,
                    &WorkClock {
                        unix_s: Some(now),
                        logical_us: Some(origin),
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(outbound.corr, action["action"]["correlation_id"]);
        }
        let pin =
            coglet_runtime::RuntimeService::work_request_binding_pin(&action["action"]).unwrap();
        Self {
            _dir: dir,
            store,
            authority,
            witness: w,
            link,
            action,
            local,
            peer,
            local_key,
            peer_key,
            pin,
        }
    }
    fn check(&mut self) -> crate::Result<Value> {
        current(
            &mut self.store,
            self.local,
            self.peer,
            &self.link.origin,
            &"5".repeat(32),
            &self.pin,
        )
    }
}
#[test]
fn original_work_store_join_is_exact_current_and_preserves_translated_outer_clock() {
    let mut f = Fixture::new();
    assert_eq!(f.check().unwrap()["body"], f.action["action"]["args"]);
    // Delivery may have already completed its peering acknowledgement.
    f.store
        .db
        .execute("UPDATE work_router_items SET state='accepted'", [])
        .unwrap();
    assert!(f.check().is_ok());
    let original = f.pin.clone();
    for field in ["deadline", "kind", "text", "call"] {
        let mut changed = f.action["action"].clone();
        changed["args"][field] = json!("changed");
        f.pin = coglet_runtime::RuntimeService::work_request_binding_pin(&changed).unwrap();
        assert!(f.check().is_err(), "{field}");
    }
    let mut changed = f.action["action"].clone();
    changed["correlation_id"] = json!("9".repeat(32));
    f.pin = coglet_runtime::RuntimeService::work_request_binding_pin(&changed).unwrap();
    assert!(f.check().is_err());
    changed = f.action["action"].clone();
    changed["deadline"] = json!(999_999);
    assert_eq!(
        coglet_runtime::RuntimeService::work_request_binding_pin(&changed).unwrap(),
        original
    );
    f.pin = original;
    let peer = f.peer;
    f.peer = SecretKey::generate().public();
    assert!(f.check().is_err());
    f.peer = peer;
    assert!(f.check().is_ok());
    f.store.work_router_revoke_link(&f.link).unwrap();
    assert!(f.check().is_err());
}
#[test]
fn original_work_store_join_refuses_cancel_policy_kill_and_revoked_authority() {
    for mode in [
        "cancel",
        "kill",
        "policy",
        "authority",
        "missing",
        "outbound_policy",
        "private",
    ] {
        let mut f = Fixture::new();
        assert!(f.check().is_ok());
        match mode {
            "cancel" => {
                f.store
                    .db
                    .execute("UPDATE work_router_items SET cancel=1", [])
                    .unwrap();
            }
            "kill" => {
                f.store.peering_latch_local_kill().unwrap();
            }
            "policy" => {
                f.store
                    .peering_set_layer_grant(AuthorityLayer::AdapterGrants, "intent.report", false)
                    .unwrap();
            }
            "outbound_policy" => {
                f.store
                    .peering_set_layer_grant(AuthorityLayer::SendingPolicy, "intent.request", false)
                    .unwrap();
            }
            "private" => {
                f.store
                    .peering_set_private_classification(
                        &PeerRoutePin {
                            household: f.link.household.clone(),
                            sender: f.link.local_router.clone(),
                            receiver: f.link.remote_router.clone(),
                            origin: f.link.origin.clone(),
                            target: f.link.executor.clone(),
                            capability: "intent.request".into(),
                        },
                        &crate::peering::PrivateClassification::MixedOrUnclassifiable,
                    )
                    .unwrap();
            }
            "authority" => {
                f.authority
                    .revoke_delegation(f.local, &f.link.origin)
                    .unwrap();
            }
            _ => {
                f.store
                    .db
                    .execute("UPDATE work_router_items SET state='returned'", [])
                    .unwrap();
            }
        }
        assert!(f.check().is_err(), "{mode}");
    }
}
#[test]
fn original_work_startup_relay_descriptors_do_not_survive_exec() {
    use std::{os::fd::AsRawFd, process::Command};
    const STAGE: &str = "COGLET_WORK_RELAY_FD_TEST";
    let name = "peering_service::work_clock::tests::original_work_startup_relay_descriptors_do_not_survive_exec";
    match std::env::var(STAGE).ok().as_deref() {
        Some("exec") => {
            for fd in [
                4,
                std::env::var("COGLET_WORK_RELAY_COPY")
                    .unwrap()
                    .parse()
                    .unwrap(),
            ] {
                assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::EBADF)
                );
            }
            println!("relay-exec-descriptors-closed");
        }
        Some("owner") => {
            let (socket, peer) = UnixStream::pair().unwrap();
            // The pair can land on fd4: keep a peer copy that dup2 cannot close.
            let high = unsafe { libc::fcntl(peer.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
            assert!(high >= 10);
            let _peer = unsafe { UnixStream::from_raw_fd(high) };
            drop(peer);
            // Only this isolated subprocess may replace fd4; never the test runner.
            let staged = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
            assert!(staged >= 10);
            assert_eq!(unsafe { libc::dup2(staged, 4) }, 4);
            assert_eq!(unsafe { libc::close(staged) }, 0);
            assert_eq!(
                unsafe { libc::fcntl(4, libc::F_GETFD) } & libc::FD_CLOEXEC,
                0
            );
            let source = Source::open(Settings {
                fd: 4,
                coglet: "coglet:test".into(),
            })
            .unwrap();
            let copy = source.socket.lock().unwrap().as_ref().unwrap().as_raw_fd();
            assert_ne!(copy, 4);
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env(STAGE, "exec")
                .env("COGLET_WORK_RELAY_COPY", copy.to_string())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("relay-exec-descriptors-closed")
            );
            println!("relay-owner-exec-verified");
        }
        _ => {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env(STAGE, "owner")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("relay-owner-exec-verified"));
        }
    }
}
#[test]
fn original_work_relay_nonblocking_endpoint_waits_for_fragmented_reply() {
    let (a, mut b) = UnixStream::pair().unwrap();
    a.set_nonblocking(true).unwrap();
    let source = Source {
        coglet: "coglet:test".into(),
        socket: Mutex::new(Some(a)),
    };
    let request = "1".repeat(32);
    let pin = "2".repeat(64);
    let handler = std::thread::spawn(move || {
        let mut frame = [0; 101];
        b.read_exact(&mut frame).unwrap();
        let mut reply = vec![84];
        reply.extend_from_slice(&frame[5..]);
        reply.extend([0xaa; 32]);
        reply.extend([0xbb; 32]);
        reply.extend(123u64.to_be_bytes());
        reply.extend(456u64.to_be_bytes());
        for chunk in reply.chunks(11) {
            std::thread::sleep(Duration::from_millis(1));
            if b.write_all(chunk).is_err() {
                break;
            }
        }
    });
    let result = source.sample(&request, &pin);
    handler.join().unwrap();
    assert_eq!(result.unwrap().logical_us, 123);
}

#[test]
fn original_work_relay_reads_a_reply_buffered_before_peer_close() {
    let (mut a, mut b) = UnixStream::pair().unwrap();
    b.write_all(b"reply").unwrap();
    drop(b);
    let until = Instant::now() + Duration::from_secs(2);
    let mut bytes = [0; 5];
    read_until(&mut a, &mut bytes, until).unwrap();
    assert_eq!(&bytes, b"reply");
    assert!(read_until(&mut a, &mut bytes, until).is_err());
}

#[test]
fn original_work_relay_pin_echo_refusal_and_poison_are_not_cached_evidence() {
    for mode in ["valid", "refused", "wrong", "closed"] {
        let (a, mut b) = UnixStream::pair().unwrap();
        let source = Source {
            coglet: "coglet:test".into(),
            socket: Mutex::new(Some(a)),
        };
        let request = "1".repeat(32);
        let pin = "2".repeat(64);
        let expected = [request.as_bytes(), pin.as_bytes()].concat();
        let handler = std::thread::spawn(move || {
            let mut frame = [0; 101];
            b.read_exact(&mut frame).unwrap();
            assert_eq!(&frame[..5], &[0, 0, 0, 97, 84]);
            assert_eq!(&frame[5..], expected);
            if mode == "closed" {
                return;
            }
            if mode == "refused" {
                b.write_all(&[82]).unwrap();
                return;
            }
            let mut bytes = vec![84];
            bytes.extend_from_slice(&expected);
            bytes.extend([0xaa; 32]);
            bytes.extend([0xbb; 32]);
            bytes.extend(123u64.to_be_bytes());
            bytes.extend(456u64.to_be_bytes());
            if mode == "wrong" {
                bytes[1] = b'9';
            }
            b.write_all(&bytes).unwrap();
        });
        let sample = source.sample(&request, &pin);
        if mode == "valid" {
            let s = sample.unwrap();
            assert_eq!((s.logical_us, s.continuous_us), (123, 456));
            assert_eq!(s.anchor, "aa".repeat(32));
        } else {
            assert!(sample.is_err());
        }
        handler.join().unwrap();
        if mode == "wrong" || mode == "closed" {
            assert!(source.socket.lock().unwrap().is_none());
        }
    }
}
