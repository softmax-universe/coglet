//! Joined trusted-local ADR-0038 saga using the real Kernel, DeviceHandler,
//! independent Authority databases and each target's real WAL. No fabricated
//! runtime acknowledgments. These are component proofs, not authenticated wire,
//! fresh guest or subprocess restart. The acceptance child separately covers
//! the local CAS/atomicity obligation; H-private remains unqualified.
use super::*;
use coglet_runtime::{
    DeviceConfig, DeviceHandler, ManageLimits, PrivateState, RuntimeService, TargetPin,
};
use std::collections::BTreeSet;
use std::time::Duration;

#[path = "private_cas_acceptance.rs"]
mod acceptance;
#[path = "private_purge_acceptance.rs"]
mod purge_acceptance;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_commit_audit_failure_keeps_real_participants_fenced() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let old = Host::new(&fx, &fx.dev_a, &[cog(&fx.a)]);
    let new = Host::new(&fx, &fx.dev_b, &[cog(&fx.b)]);
    provision(&fx, &old, &new).await;
    let (a, b) = (cog(&fx.a), cog(&fx.b));
    let mut store = fx.store();
    let raw = fx.raw();
    let batch = [fx.event("speech.start", 1)];
    assert_eq!(store.admit_events("old-peer", &a, 0, &batch).unwrap(), 1);
    let stale = k.private_deliveries(&a, &fx.source, 1).await.unwrap();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].1, batch[0]);
    assert!(holds_secret(&raw));
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(605, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    old.handler.pin_private_transfer(&prep).await.unwrap();
    new.handler.pin_private_transfer(&prep).await.unwrap();
    let acks = [
        old.handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .unwrap(),
        new.handler
            .prepare_private_transfer(&prep, &new.key)
            .await
            .unwrap(),
    ];
    // Fail after the router's policy update, payload purge and terminal receipt
    // update have executed. Its whole local transaction must roll back; the
    // already-committed receiver preparations must NOT roll back with it.
    raw.execute_batch("CREATE TRIGGER fail_joined_commit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.phase')='committed' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END;").unwrap();
    assert!(
        k.commit_private_transfer("admin", &id(605), &acks, &fx.hub)
            .await
            .is_err()
    );
    let policy = fx.open().private_policy(&fx.source).await.unwrap().unwrap();
    assert_eq!(
        (policy.owner, policy.epoch, policy.fenced),
        (a.clone(), 1, true)
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='committed'"
        ),
        0
    );
    assert_eq!(
        count(
            &raw,
            "SELECT count(*) FROM private_transfer WHERE state='prepared' AND ack_digests IS NULL"
        ),
        1
    );
    assert!(
        holds_secret(&raw),
        "failed transaction must not pretend to have purged storage"
    );
    assert!(k.private_deliveries(&a, &fx.source, 1).await.is_err());
    assert!(k.private_deliveries(&b, &fx.source, 2).await.is_err());
    let old = old.reopen(&fx, &fx.a).await;
    let new = new.reopen(&fx, &fx.b).await;
    for (host, target) in [(&old, &fx.a), (&new, &fx.b)] {
        assert_eq!(host.state(&fx, target).await.state, PrivateState::Fenced);
        assert!(host.export(&fx, target, "alice").is_err());
    }
    raw.execute_batch("DROP TRIGGER fail_joined_commit")
        .unwrap();
    let cert = fx
        .open()
        .commit_private_transfer("admin", &id(605), &acks, &fx.hub)
        .await
        .unwrap();
    assert!(
        !holds_secret(&raw),
        "successful commit must remove plaintext retry retention too"
    );
    assert_eq!(count(&raw, "SELECT count(*) FROM events"), 0);
    assert_eq!(store.admit_events("old-peer", &a, 0, &batch).unwrap(), 1);
    assert!(
        !holds_secret(&raw),
        "same-ID receipt retry cannot resurrect old plaintext"
    );
    for host in [&old, &new] {
        host.handler.commit_private_transfer(&cert).await.unwrap();
    }
    assert!(
        store.admit_events("new-peer", &b, 0, &batch).is_err(),
        "source watermark must carry across ownership"
    );
    assert_eq!(
        store
            .admit_events("new-peer", &b, 0, &[fx.event("speech.start", 2)])
            .unwrap(),
        1
    );
    let live = k.private_deliveries(&b, &fx.source, 2).await.unwrap();
    assert_eq!(live.len(), 1);
    assert!(
        k.ack_private_events(&a, &fx.source, 1, &stale[0].0)
            .await
            .is_err()
    );
    assert!(
        k.ack_private_events(&b, &fx.source, 1, &live[0].0)
            .await
            .is_err()
    );
    assert_eq!(k.private_deliveries(&b, &fx.source, 2).await.unwrap(), live);
    new.handler
        .bind_private_actor(&b, &fx.source, 2, "bob")
        .await
        .unwrap();
    let permit = new.export(&fx, &fx.b, "bob").unwrap();
    new.handler.recheck_private_export(&permit).unwrap();
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    k.ack_private_events(&b, &fx.source, 2, &live[0].0)
        .await
        .unwrap();
    assert!(
        k.private_deliveries(&b, &fx.source, 2)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_saga_reopen_preserves_each_incomplete_phase() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let old = Host::new(&fx, &fx.dev_a, &[cog(&fx.a)]);
    let new = Host::new(&fx, &fx.dev_b, &[cog(&fx.b)]);
    provision(&fx, &old, &new).await;
    let req = || fx.req(604, &fx.a, 1, &fx.b, &["speech.start"]);
    let prep = k
        .prepare_private_transfer("admin", req(), &fx.hub)
        .await
        .unwrap();
    drop(k);
    let k = fx.open();
    assert!(k.private_policy(&fx.source).await.unwrap().unwrap().fenced);
    assert_eq!(
        k.prepare_private_transfer("admin", req(), &fx.hub)
            .await
            .unwrap()
            .encode(),
        prep.encode()
    );
    // Router fencing alone does NOT revoke runtime exports. Old publications
    // remain governed by runtime state until the required participant prepares.
    assert!(old.export(&fx, &fx.a, "alice").is_ok());
    old.handler.pin_private_transfer(&prep).await.unwrap();
    new.handler.pin_private_transfer(&prep).await.unwrap();
    let old_ack = old
        .handler
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    let old = old.reopen(&fx, &fx.a).await;
    let new = new.reopen(&fx, &fx.b).await;
    assert_eq!(old.state(&fx, &fx.a).await.state, PrivateState::Fenced);
    assert_eq!(new.state(&fx, &fx.b).await.state, PrivateState::Observer);
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    assert!(new.export(&fx, &fx.b, "bob").is_err());
    assert_eq!(
        old.handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .unwrap()
            .encode(),
        old_ack.encode()
    );
    assert!(
        k.commit_private_transfer("admin", &id(604), std::slice::from_ref(&old_ack), &fx.hub)
            .await
            .is_err()
    );
    // The still-unprepared participant's local exact-intent approval survives.
    let new_ack = new
        .handler
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    let acks = [old_ack, new_ack];
    let cert = k
        .commit_private_transfer("admin", &id(604), &acks, &fx.hub)
        .await
        .unwrap();
    drop(k);
    let k = fx.open();
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().epoch,
        2
    );
    assert_eq!(
        k.commit_private_transfer("admin", &id(604), &acks, &fx.hub)
            .await
            .unwrap()
            .encode(),
        cert.encode()
    );
    // Router COMMIT and even the old runtime's completed certificate do not
    // activate a new runtime that has not consumed its matching certificate.
    old.handler.commit_private_transfer(&cert).await.unwrap();
    let old = old.reopen(&fx, &fx.a).await;
    let new = new.reopen(&fx, &fx.b).await;
    assert_eq!(old.state(&fx, &fx.a).await.state, PrivateState::Revoked);
    assert_eq!(new.state(&fx, &fx.b).await.state, PrivateState::Fenced);
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    assert!(new.export(&fx, &fx.b, "bob").is_err());
    new.handler.commit_private_transfer(&cert).await.unwrap();
    let new = new.reopen(&fx, &fx.b).await;
    assert_eq!(new.state(&fx, &fx.b).await.state, PrivateState::Owner);
    assert!(new.export(&fx, &fx.b, "alice").is_err());
    new.handler
        .bind_private_actor(&cog(&fx.b), &fx.source, 2, "bob")
        .await
        .unwrap();
    let new = new.reopen(&fx, &fx.b).await;
    let fresh = new.export(&fx, &fx.b, "bob").unwrap();
    assert_eq!(fresh.epoch(), 2);
    new.handler.recheck_private_export(&fresh).unwrap();
    // Identical startup provisioning cannot resurrect the old owner's epoch.
    assert!(
        old.handler
            .provision_private_owner(
                &cog(&fx.a),
                &fx.source,
                vec!["speech.end".into(), "speech.start".into()],
                BTreeSet::from(["alice".into()])
            )
            .await
            .is_err()
    );
    assert!(old.export(&fx, &fx.a, "alice").is_err());
}

struct Host {
    root: tempfile::TempDir,
    key: SecretKey,
    config: DeviceConfig,
    handler: DeviceHandler,
}
impl Host {
    fn new(fx: &Fx, key: &SecretKey, targets: &[String]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let cases: Value =
            serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
        let mut setup = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no-effects")
            .unwrap()["steps"][0]["send"]
            .clone();
        setup["initial_files"]
            .as_object_mut()
            .unwrap()
            .retain(|p, _| !p.starts_with("/data/"));
        let wal_root = root.path().join("wal");
        for target in targets {
            let path = wal_root
                .join(coglet_runtime::digest(target.as_bytes()))
                .join("state.wal");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut target_setup = setup.clone();
            target_setup["manifest"]["id"] = json!(target);
            let statement = json!({"purpose":"hub-ref","hub":fx.hub.public().to_string(),
                "coglet":target,"ref":"refs/heads/hub","old":null,"new":"a".repeat(40),
                "archive_sha256":"0".repeat(64),"generation":1});
            let preimage = coglet_proto::signing::preimage("hub-ref", &statement).unwrap();
            let identity = json!({"live_commit":"a".repeat(40),"initial":{
                "signer":fx.hub.public().to_string(),"statement":statement,
                "signature":hex::encode(fx.hub.sign(&preimage).to_bytes())}});
            let mut service = RuntimeService::open(&path, &target_setup, 128).unwrap();
            service.managed_install(&identity, &"f".repeat(32)).unwrap();
        }
        let config = DeviceConfig {
            hub: fx.hub.public(),
            device: key.public(),
            wal_root,
            quarantine: root.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":"x","operations":[],"resources":[]}),
            kill_switch: None,
            targets: targets
                .iter()
                .map(|target| {
                    (
                        target.clone(),
                        TargetPin {
                            contract_profile: Default::default(),
                            gateway_origin: None,
                            trusted_extension_catalog: None,
                            trusted_extension_catalogs: None,
                            trace_archive: None,
                            manage: ManageLimits::default(),
                            grant_generation: 0,
                            delegation_generation: 1,
                            native_schedule: None,
                        },
                    )
                })
                .collect(),
            adapter: None,
            profile: None,
        };
        let handler = DeviceHandler::new(
            config.clone(),
            Authority::open(root.path().join("authority.db")).unwrap(),
            root.path().join("no-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap();
        Self {
            root,
            key: key.clone(),
            config,
            handler,
        }
    }

    // A clean library close/reopen, NOT daemon SIGKILL or authenticated reconnect.
    // Retained startup pins are deliberately identical; WAL policy must win.
    async fn reopen(self, fx: &Fx, target: &SecretKey) -> Self {
        let Self {
            root,
            key,
            config,
            handler,
        } = self;
        drop(handler);
        let handler = DeviceHandler::new(
            config.clone(),
            Authority::open(root.path().join("authority.db")).unwrap(),
            root.path().join("no-validator"),
            Arc::new(|| Some(1)),
        )
        .unwrap();
        // A bounded recovery pass may still hold the previous handler alive.
        // Retry only the exact WAL-owner refusal, never a policy/storage failure.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match handler.private_status(&cog(target), &fx.source).await {
                    Ok(Some(_)) => break,
                    Err(e) if e.starts_with("WAL already owned:") => tokio::task::yield_now().await,
                    other => panic!("unexpected reopened binding outcome: {other:?}"),
                }
            }
        })
        .await
        .expect("previous handler did not release WAL ownership");
        Self {
            root,
            key,
            config,
            handler,
        }
    }
    fn export(
        &self,
        fx: &Fx,
        target: &SecretKey,
        actor: &str,
    ) -> coglet_runtime::Result<coglet_runtime::PrivateExportPermit> {
        self.handler
            .authorize_private_export(&cog(target), &fx.source, "speech.start", actor)
    }
    async fn state(&self, fx: &Fx, target: &SecretKey) -> coglet_runtime::PrivateStatus {
        self.handler
            .private_status(&cog(target), &fx.source)
            .await
            .unwrap()
            .unwrap()
    }
}

async fn provision(fx: &Fx, old: &Host, new: &Host) {
    old.handler
        .provision_private_owner(
            &cog(&fx.a),
            &fx.source,
            vec!["speech.end".into(), "speech.start".into()],
            BTreeSet::from(["alice".into()]),
        )
        .await
        .unwrap();
    new.handler
        .provision_private_observer(&cog(&fx.b), &fx.source, 1)
        .await
        .unwrap();
    assert!(old.export(fx, &fx.a, "alice").is_ok());
    assert!(old.export(fx, &fx.a, "subscription-only").is_err());
    assert!(new.export(fx, &fx.b, "alice").is_err());
}

async fn wait_fenced(host: &Host, fx: &Fx, target: &SecretKey) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if host.state(fx, target).await.state == PrivateState::Fenced {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("durable receiver preparation never reached the deny-all state");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_saga_requires_each_real_runtime_ack_after_drain() {
    let fx = Fx::new();
    let k = fx.ready().await;
    let old = Host::new(&fx, &fx.dev_a, &[cog(&fx.a)]);
    let new = Host::new(&fx, &fx.dev_b, &[cog(&fx.b)]);
    provision(&fx, &old, &new).await;
    // A permit is an actual short publication critical section, not a fake ack.
    let permit = old.export(&fx, &fx.a, "alice").unwrap();
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(601, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    // A signed router preparation alone is insufficient local authorization.
    assert!(
        old.handler
            .prepare_private_transfer(&prep, &old.key)
            .await
            .is_err()
    );
    assert_eq!(old.state(&fx, &fx.a).await.state, PrivateState::Owner);
    old.handler.pin_private_transfer(&prep).await.unwrap();
    new.handler.pin_private_transfer(&prep).await.unwrap();
    let (h, p, key) = (old.handler.clone(), prep.clone(), old.key.clone());
    let mut pending = tokio::spawn(async move { h.prepare_private_transfer(&p, &key).await });
    wait_fenced(&old, &fx, &fx.a).await;
    assert!(old.handler.recheck_private_export(&permit).is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut pending)
            .await
            .is_err(),
        "old participant must not acknowledge before publication custody drains"
    );
    let new_ack = new
        .handler
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    // An independent router/SQLite connection sees the pending fence and cannot
    // activate from only the available participant's genuine acknowledgment.
    let other = fx.open();
    assert!(
        other
            .commit_private_transfer("admin", &id(601), std::slice::from_ref(&new_ack), &fx.hub)
            .await
            .is_err()
    );
    assert!(
        other
            .private_policy(&fx.source)
            .await
            .unwrap()
            .unwrap()
            .fenced
    );
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    assert!(new.export(&fx, &fx.b, "alice").is_err());
    drop(permit);
    let old_ack = tokio::time::timeout(Duration::from_secs(3), pending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    old_ack
        .verify(&prep, &old.key.public().to_string())
        .unwrap();
    new_ack
        .verify(&prep, &new.key.public().to_string())
        .unwrap();
    let acks = [old_ack, new_ack];
    let cert = other
        .commit_private_transfer("admin", &id(601), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(
        k.private_policy(&fx.source).await.unwrap().unwrap().owner,
        cog(&fx.b)
    );
    // Router activation does not self-provision the receiving runtime.
    assert!(new.export(&fx, &fx.b, "alice").is_err());
    old.handler.commit_private_transfer(&cert).await.unwrap();
    new.handler.commit_private_transfer(&cert).await.unwrap();
    assert_eq!(old.state(&fx, &fx.a).await.state, PrivateState::Revoked);
    let current = new.state(&fx, &fx.b).await;
    assert_eq!((current.state, current.epoch), (PrivateState::Owner, 2));
    assert_eq!(current.kinds, ["speech.start"]);
    assert!(
        current.actors.is_empty(),
        "transfer must not inherit actor authority"
    );
    assert!(new.export(&fx, &fx.b, "alice").is_err());
    new.handler
        .bind_private_actor(&cog(&fx.b), &fx.source, 2, "bob")
        .await
        .unwrap();
    let fresh = new.export(&fx, &fx.b, "bob").unwrap();
    assert!(
        new.handler
            .authorize_private_export(&cog(&fx.b), &fx.source, "speech.end", "bob")
            .is_err()
    );
    assert_eq!(fresh.epoch(), 2);
    new.handler.recheck_private_export(&fresh).unwrap();
    assert!(old.export(&fx, &fx.a, "alice").is_err());
    assert!(new.export(&fx, &fx.b, "subscription-only").is_err());
    assert!(
        new.handler
            .bind_private_actor(&cog(&fx.b), &fx.source, 1, "alice")
            .await
            .is_err()
    );
    // Independent runtime Authority peer-grant tables remain empty. This is
    // not an adapter-lease assertion: those belong to separate WAL state.
    for host in [&old, &new] {
        let authority = Connection::open(host.root.path().join("authority.db")).unwrap();
        assert_eq!(count(&authority, "SELECT count(*) FROM proto_grants"), 0);
    }
    let retry = k
        .commit_private_transfer("admin", &id(601), &acks, &fx.hub)
        .await
        .unwrap();
    assert_eq!(retry.encode(), cert.encode());
    // Identical historical retries are lookup-only even with a live new permit.
    assert_eq!(
        new.handler
            .prepare_private_transfer(&prep, &new.key)
            .await
            .unwrap()
            .encode(),
        acks[1].encode()
    );
    new.handler.commit_private_transfer(&retry).await.unwrap();
    new.handler.recheck_private_export(&fresh).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ownership_joined_same_runtime_reverse_transfer_keeps_old_epochs_dead() {
    let mut fx = Fx::new();
    fx.dev_b = fx.dev_a.clone();
    let k = fx.ready().await;
    let host = Host::new(&fx, &fx.dev_a, &[cog(&fx.a), cog(&fx.b)]);
    provision(&fx, &host, &host).await;
    let prep = k
        .prepare_private_transfer(
            "admin",
            fx.req(602, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    host.handler.pin_private_transfer(&prep).await.unwrap();
    let ack = host
        .handler
        .prepare_private_transfer(&prep, &host.key)
        .await
        .unwrap();
    assert_eq!(host.state(&fx, &fx.a).await.state, PrivateState::Fenced);
    assert_eq!(host.state(&fx, &fx.b).await.state, PrivateState::Fenced);
    // Participant set is distinct runtimes, not coglets. Duplicate ack rejected.
    assert!(
        k.commit_private_transfer("admin", &id(602), &[ack.clone(), ack.clone()], &fx.hub)
            .await
            .is_err()
    );
    let cert = k
        .commit_private_transfer("admin", &id(602), std::slice::from_ref(&ack), &fx.hub)
        .await
        .unwrap();
    host.handler.commit_private_transfer(&cert).await.unwrap();
    host.handler
        .bind_private_actor(&cog(&fx.b), &fx.source, 2, "bob")
        .await
        .unwrap();
    let b_permit = host.export(&fx, &fx.b, "bob").unwrap();
    host.handler.recheck_private_export(&b_permit).unwrap();
    drop(b_permit);
    // Reverse through the same production APIs, not locally manufactured terms.
    let reverse = k
        .prepare_private_transfer(
            "admin",
            fx.req(603, &fx.b, 2, &fx.a, &["speech.start"]),
            &fx.hub,
        )
        .await
        .unwrap();
    host.handler.pin_private_transfer(&reverse).await.unwrap();
    let reverse_ack = host
        .handler
        .prepare_private_transfer(&reverse, &host.key)
        .await
        .unwrap();
    let reversed = k
        .commit_private_transfer("admin", &id(603), &[reverse_ack], &fx.hub)
        .await
        .unwrap();
    host.handler
        .commit_private_transfer(&reversed)
        .await
        .unwrap();
    assert!(
        host.export(&fx, &fx.a, "alice").is_err(),
        "epoch-one actor must not revive on A->B->A"
    );
    assert!(host.export(&fx, &fx.b, "bob").is_err());
    assert!(
        host.handler
            .bind_private_actor(&cog(&fx.a), &fx.source, 1, "alice")
            .await
            .is_err()
    );
    host.handler
        .bind_private_actor(&cog(&fx.a), &fx.source, 3, "carol")
        .await
        .unwrap();
    let a_permit = host.export(&fx, &fx.a, "carol").unwrap();
    assert_eq!(a_permit.epoch(), 3);
    // Replaying every earlier phase is terminal lookup only, never rollback.
    assert_eq!(
        k.prepare_private_transfer(
            "admin",
            fx.req(602, &fx.a, 1, &fx.b, &["speech.start"]),
            &fx.hub
        )
        .await
        .unwrap()
        .encode(),
        prep.encode()
    );
    assert_eq!(
        host.handler
            .prepare_private_transfer(&prep, &host.key)
            .await
            .unwrap()
            .encode(),
        ack.encode()
    );
    let retry = k
        .commit_private_transfer("admin", &id(602), &[ack], &fx.hub)
        .await
        .unwrap();
    host.handler.commit_private_transfer(&retry).await.unwrap();
    assert_eq!(host.state(&fx, &fx.a).await.epoch, 3);
    assert_eq!(
        fx.open()
            .private_policy(&fx.source)
            .await
            .unwrap()
            .unwrap()
            .epoch,
        3
    );
    host.handler.recheck_private_export(&a_permit).unwrap();
    assert!(host.export(&fx, &fx.a, "alice").is_err());
    assert!(host.export(&fx, &fx.b, "bob").is_err());
}
