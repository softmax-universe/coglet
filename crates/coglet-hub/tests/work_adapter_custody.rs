//! Durable original-action custody for the WorkRouter adapter (Store primitive).
//! Real on-disk Stores on independent connections, real Authority enrollment.
//! Synthetic data only; no socket, runtime, model or serving loop is involved.
use coglet_hub::{
    Error, Store,
    memory_boundary::Witness,
    work_router::{
        AdapterEpoch, AdapterNow, MAX_ACTIONS, WitnessPin, WorkClock, WorkLink, WorkRole,
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use iroh::SecretKey;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const SURFACE: &str = "surface:abababababababababababababababababababababababababababababababab";
const SURFACE2: &str = "surface:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const EXPIRES: u64 = 10_000_000;

struct Env {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: Store,
    authority: Authority,
    w: Witness,
    face: String,
    owner: String,
    exec: String,
}
fn witness_of(w: &Witness) -> Witness {
    Witness {
        hub: w.hub,
        device: w.device,
        target: w.target.clone(),
        scope: w.scope.clone(),
        grant: w.grant.clone(),
        delegation_generation: w.delegation_generation,
    }
}
fn now_of(adapter_us: u64, work_us: u64) -> AdapterNow {
    AdapterNow {
        adapter_us: Some(adapter_us),
        work: WorkClock {
            unix_s: Some(100),
            logical_us: Some(work_us),
        },
    }
}
fn now() -> AdapterNow {
    now_of(1_000, 100)
}
impl Env {
    fn new(private: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let mut store = Store::open(&path).unwrap();
        let authority = Authority::open(&path).unwrap();
        let coglet = SecretKey::generate();
        let hub = SecretKey::generate().public();
        let device = SecretKey::generate().public();
        let target = format!("coglet:{}", coglet.public());
        let scope = Scope {
            actor: format!("hub:{hub}"),
            ticket: None,
        };
        let grant = Grant {
            method: "hub.inbox".into(),
            target: Some(target.clone()),
            generation: 5,
            expires: u64::MAX,
        };
        authority.open_window(Duration::from_secs(60)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = coglet.sign(&signing::preimage("delegation", &statement).unwrap());
        authority.accept_delegation(hub, device, &target, &json!({"statement":statement,"signer":coglet.public().to_string(),"signature":hex::encode(sig.to_bytes())}), || Some(10)).unwrap();
        let w = Witness {
            hub,
            device,
            target: target.clone(),
            scope,
            grant,
            delegation_generation: 4,
        };
        let owner = format!("coglet:{}", "0b".repeat(32));
        let exec = format!("coglet:{}", "0c".repeat(32));
        let h = || format!("hub:{}", SecretKey::generate().public());
        let link = WorkLink {
            role: WorkRole::Origin,
            household: "7".repeat(32),
            local_router: h(),
            remote_router: h(),
            origin: target.clone(),
            owner: owner.clone(),
            executor: exec.clone(),
            send_actor: "a1".repeat(32),
            send_ticket: None,
            recv_actor: "b2".repeat(32),
            recv_ticket: None,
            private: private.then(|| coglet_hub::work_router::PrivateBinding {
                source: "src".into(),
                epoch: 1,
            }),
            clock_offset: 0,
            witness: WitnessPin::of(&w),
        };
        store.work_router_pin_link(&link).unwrap();
        let mut env = Self {
            _dir: dir,
            path,
            store,
            authority,
            w,
            face: target,
            owner,
            exec,
        };
        env.pin(SURFACE, 1);
        env
    }
    fn epoch(&self, surface: &str, grant_epoch: u64) -> AdapterEpoch {
        AdapterEpoch {
            surface: surface.into(),
            role: WorkRole::Origin,
            coglet: self.face.clone(),
            grant_epoch,
            expires_us: EXPIRES,
            witness: WitnessPin::of(&self.w),
        }
    }
    fn pin(&mut self, surface: &str, epoch: u64) {
        let e = self.epoch(surface, epoch);
        self.store.work_adapter_pin_epoch(&e).unwrap();
    }
    fn reopen(&mut self) {
        self.store = Store::open(&self.path).unwrap();
    }
    fn request(&self, id: &str, deadline: u64) -> Value {
        json!({"request":id,"owner":self.owner,"executor":self.exec,"turn":"11".repeat(16),
               "call":id,"epoch":1,"deadline":deadline,"kind":"ask","text":"synthetic question"})
    }
    fn act(
        &self,
        epoch: u64,
        id: &str,
        cap: &str,
        args: Value,
        deadline: u64,
        corr: &str,
    ) -> Value {
        json!({"grant_epoch":epoch,"action":{"coglet":self.face,"id":id,"capability":cap,
               "args":args,"deadline":deadline,"correlation_id":corr}})
    }
    fn req_act(&self, id: &str, corr: &str) -> Value {
        self.act(
            1,
            id,
            "intent.request",
            self.request(id, 5_000_000),
            1_000_000,
            corr,
        )
    }
    fn cancel_act(&self, id: &str, aid: &str, corr: &str) -> Value {
        let c = json!({"request":id,"owner":self.owner,"executor":self.exec,"turn":"11".repeat(16),
                       "call":id,"epoch":1,"deadline":5_000_000u64});
        self.act(1, aid, "intent.cancel", c, 1_000_000, corr)
    }
    fn go(&mut self, act: &Value) -> Result<coglet_hub::work_router::ActOutcome, Error> {
        let w = witness_of(&self.w);
        self.store.work_adapter_act(SURFACE, &w, act, &now())
    }
    fn raw(&self) -> rusqlite::Connection {
        let c = rusqlite::Connection::open(&self.path).unwrap();
        coglet_hub::sqlite::busy_timeout(&c, Duration::from_secs(5)).unwrap();
        c
    }
}
fn id(c: &str) -> String {
    c.repeat(32)
}

#[test]
fn origin_request_receipt_envelope_and_correlation_commit_together_and_survive_reopen() {
    let mut env = Env::new(false);
    let (rid, corr) = (id("5"), id("8"));
    let act = env.req_act(&rid, &corr);
    let out = env.go(&act).unwrap();
    assert!(out.accepted && !out.replayed);
    assert_eq!(out.state.as_deref(), Some("admitted"));
    assert_eq!(
        out.receipt,
        json!({"id":rid,"correlation_id":corr,"accepted":true})
    );
    // Independent connection: the full envelope, epoch and correlation are retained.
    let other = Store::open(&env.path).unwrap();
    let rec = other.work_adapter_action(&env.face, &rid).unwrap().unwrap();
    assert_eq!(rec.envelope, json!({"surface":SURFACE,"act":act}));
    assert_eq!(
        (rec.grant_epoch, rec.correlation.as_str()),
        (1, corr.as_str())
    );
    assert_eq!(rec.request.as_deref(), Some(rid.as_str()));
    assert_eq!(rec.receipt, out.receipt);
    assert_eq!(
        other
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    drop(other);
    env.reopen();
    let audit = env.store.audit().unwrap();
    // Exact retry after reopen, long after the envelope deadline and the epoch
    // expiry: lookup-only. No Witness, no clock, no new audit, no state change.
    let late = now_of(EXPIRES * 3, 9_000_000);
    let w = witness_of(&env.w);
    let again = env
        .store
        .work_adapter_act(SURFACE, &w, &act, &late)
        .unwrap();
    assert!(again.replayed && again.accepted && again.state.is_none());
    assert_eq!(again.receipt, out.receipt);
    assert_eq!(
        env.store
            .work_adapter_lookup(SURFACE, &act)
            .unwrap()
            .unwrap(),
        again
    );
    assert_eq!(env.store.audit().unwrap(), audit);
    // Replay does not even consult Authority: still answered after revocation.
    env.authority.revoke_peer(env.w.hub).unwrap();
    assert!(
        env.store
            .work_adapter_lookup(SURFACE, &act)
            .unwrap()
            .unwrap()
            .accepted
    );
    // Changed bytes, epoch or surface for the same (coglet, id) conflict.
    let mut changed = act.clone();
    changed["action"]["args"]["text"] = json!("different question");
    for bad in [
        changed,
        {
            let mut a = act.clone();
            a["action"]["deadline"] = json!(1_000_001u64);
            a
        },
        {
            let mut a = act.clone();
            a["grant_epoch"] = json!(2u64);
            a
        },
    ] {
        assert!(matches!(
            env.store.work_adapter_lookup(SURFACE, &bad),
            Err(Error::Conflict(_))
        ));
    }
    env.pin(SURFACE2, 1);
    assert!(matches!(
        env.store.work_adapter_lookup(SURFACE2, &act),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        env.store
            .work_adapter_lookup(&format!("surface:{}", "ee".repeat(32)), &act),
        Err(Error::Denied)
    ));
}

#[test]
fn audit_or_storage_failure_rolls_back_whole_admission_and_same_id_retry_repairs() {
    let mut env = Env::new(false);
    let (rid, corr) = (id("5"), id("8"));
    let act = env.req_act(&rid, &corr);
    let base = env.store.audit().unwrap();
    // Fail the ADAPTER audit record (last write) and, separately, the inner
    // WorkRouter admission audit (first write): both leave nothing behind.
    for pattern in ["%work_adapter.act%", "%work_router.admit%"] {
        env.raw()
            .execute_batch(&format!(
                "CREATE TRIGGER fail_audit BEFORE INSERT ON audit WHEN NEW.record LIKE '{pattern}'
                 BEGIN SELECT RAISE(ABORT,'injected audit failure'); END;"
            ))
            .unwrap();
        assert!(matches!(env.go(&act), Err(Error::Storage(_))));
        assert_eq!(env.store.audit().unwrap(), base);
        assert!(
            env.store
                .work_adapter_action(&env.face, &rid)
                .unwrap()
                .is_none()
        );
        assert!(
            env.store
                .work_router_state(WorkRole::Origin, &rid)
                .unwrap()
                .is_none()
        );
        // Lookup sees no record, so a repair attempt is not a replay.
        assert!(
            env.store
                .work_adapter_lookup(SURFACE, &act)
                .unwrap()
                .is_none()
        );
        env.raw().execute_batch("DROP TRIGGER fail_audit;").unwrap();
    }
    // Repair: the identical retry now admits exactly once.
    let out = env.go(&act).unwrap();
    assert!(out.accepted && !out.replayed);
    assert_eq!(env.store.audit().unwrap().len(), base.len() + 2);
    // Replay of the repaired record neither re-audits nor re-admits.
    let again = env.go(&act).unwrap();
    assert!(again.replayed);
    assert_eq!(env.store.audit().unwrap().len(), base.len() + 2);
}

#[test]
fn semantic_refusals_are_durable_and_original_retry_replays_the_rejection() {
    let mut env = Env::new(false);
    // Nested request deadline already expired on the router clock.
    let (rid, corr) = (id("6"), id("9"));
    let stale = env.act(
        1,
        &rid,
        "intent.request",
        env.request(&rid, 50),
        1_000_000,
        &corr,
    );
    let out = env.go(&stale).unwrap();
    assert!(!out.accepted);
    assert_eq!(out.receipt["error"]["code"], "deadline_exceeded");
    assert!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .is_none(),
        "refused work leaves no router item"
    );
    env.reopen();
    // Original retry replays the SAME rejection even at a clock where the
    // request would now be admissible; it never re-admits.
    let w = witness_of(&env.w);
    let fresh_clock = now_of(1_000, 10);
    let again = env
        .store
        .work_adapter_act(SURFACE, &w, &stale, &fresh_clock)
        .unwrap();
    assert!(again.replayed && !again.accepted);
    assert_eq!(again.receipt, out.receipt);
    assert!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .is_none()
    );
    // A NEW ID is the only way forward.
    let (rid2, corr2) = (id("7"), id("a"));
    assert!(env.go(&env.req_act(&rid2, &corr2)).unwrap().accepted);
    // Same request id with different action id: request/id binding is refused.
    let (aid, mismatch) = (id("b"), id("c"));
    let bad = env.act(
        1,
        &aid,
        "intent.request",
        env.request(&mismatch, 5_000_000),
        1_000_000,
        &id("d"),
    );
    let out = env.go(&bad).unwrap();
    assert!(!out.accepted && out.receipt["error"]["code"] == "invalid_argument");
    // Farther than 60 s ahead on the adapter clock, and already expired.
    for (aid, deadline, code) in [
        (id("e"), 1_000 + 60_000_001, "invalid_argument"),
        (id("f"), 1_000, "deadline_exceeded"),
    ] {
        let a = env.act(
            1,
            &aid,
            "intent.request",
            env.request(&aid, 5_000_000),
            deadline,
            &id("1"),
        );
        let out = env.go(&a).unwrap();
        assert_eq!(out.receipt["error"]["code"], code);
    }
    // Executor-only capability on an origin surface.
    let a = env.act(
        1,
        &id("2"),
        "intent.complete",
        json!({}),
        1_000_000,
        &id("3"),
    );
    assert!(!env.go(&a).unwrap().accepted);
}

#[test]
fn stale_or_expired_epoch_refuses_new_ids_but_original_ids_replay_historical_receipts() {
    let mut env = Env::new(false);
    let (rid, corr) = (id("5"), id("8"));
    let act = env.req_act(&rid, &corr);
    assert!(env.go(&act).unwrap().accepted);
    env.pin(SURFACE, 2);
    // Epoch 1 is fenced for NEW ids; epoch 2 is current.
    let (n1, n2) = (id("6"), id("7"));
    let old = env.req_act(&n1, &id("9"));
    let out = env.go(&old).unwrap();
    assert!(!out.accepted && out.receipt["error"]["code"] == "permission_denied");
    let cur = env.act(
        2,
        &n2,
        "intent.request",
        env.request(&n2, 5_000_000),
        1_000_000,
        &id("a"),
    );
    assert!(env.go(&cur).unwrap().accepted);
    // The old accepted action still replays its historical accepted receipt.
    let r = env.go(&act).unwrap();
    assert!(r.replayed && r.accepted);
    // Adapter-clock expiry of the current epoch refuses a NEW id (durably).
    let n3 = id("b");
    let exp = env.act(
        2,
        &n3,
        "intent.request",
        env.request(&n3, 5_000_000),
        EXPIRES + 1_000,
        &id("c"),
    );
    let w = witness_of(&env.w);
    let out = env
        .store
        .work_adapter_act(SURFACE, &w, &exp, &now_of(EXPIRES, 100))
        .unwrap();
    assert!(!out.accepted);
    // Epoch/seq bookkeeping is monotone and bounded.
    // Re-pinning identical old bytes is a no-op and never lowers the epoch;
    // different bytes for an old epoch are refused.
    env.store
        .work_adapter_pin_epoch(&env.epoch(SURFACE, 1))
        .unwrap();
    assert_eq!(
        env.store
            .work_adapter_surface_state(SURFACE)
            .unwrap()
            .unwrap()
            .0,
        2
    );
    let mut old_changed = env.epoch(SURFACE, 1);
    old_changed.expires_us += 1;
    assert!(matches!(
        env.store.work_adapter_pin_epoch(&old_changed),
        Err(Error::Denied)
    ));
    let mut changed = env.epoch(SURFACE, 2);
    changed.expires_us += 1;
    assert!(matches!(
        env.store.work_adapter_pin_epoch(&changed),
        Err(Error::Denied)
    ));
    env.store
        .work_adapter_pin_epoch(&env.epoch(SURFACE, 2))
        .unwrap();
    assert_eq!(env.store.work_adapter_reserve_seq(SURFACE, 3).unwrap(), 1);
    env.reopen();
    assert_eq!(env.store.work_adapter_reserve_seq(SURFACE, 1).unwrap(), 4);
    assert_eq!(
        env.store.work_adapter_surface_state(SURFACE).unwrap(),
        Some((2, 4))
    );
    for n in [0, 129] {
        assert!(matches!(
            env.store.work_adapter_reserve_seq(SURFACE, n),
            Err(Error::Invalid)
        ));
    }
    // Triggers forbid rollback, rewrite, deletion AND replacement collisions
    // even when SQLite's recursive delete triggers are disabled (the default).
    let raw = env.raw();
    raw.pragma_update(None, "recursive_triggers", false)
        .unwrap();
    let before = env.store.work_adapter_action(&env.face, &rid).unwrap();
    assert!(raw.execute(
        "INSERT OR REPLACE INTO work_adapter_surfaces SELECT surface,role,coglet,1,0 FROM work_adapter_surfaces WHERE surface=?1",
        [SURFACE],
    ).is_err());
    assert_eq!(
        env.store.work_adapter_surface_state(SURFACE).unwrap(),
        Some((2, 4))
    );
    // Different primary key but identical accepted request: the secondary
    // unique index must not delete original correlation/custody via REPLACE.
    assert!(raw.execute(
        "INSERT OR REPLACE INTO work_adapter_actions SELECT coglet,?1,surface,grant_epoch,capability,correlation,envelope,envelope_digest,witness_digest,accepted,receipt,request FROM work_adapter_actions WHERE coglet=?2 AND id=?3",
        rusqlite::params![id("e"), env.face, rid],
    ).is_err());
    assert_eq!(
        env.store.work_adapter_action(&env.face, &rid).unwrap(),
        before
    );
    for sql in [
        "UPDATE work_adapter_surfaces SET grant_epoch=1",
        "UPDATE work_adapter_surfaces SET source_seq=0",
        "DELETE FROM work_adapter_surfaces",
        "UPDATE work_adapter_actions SET accepted=0",
        "DELETE FROM work_adapter_actions",
        "DELETE FROM work_adapter_epochs",
        "INSERT OR REPLACE INTO work_adapter_epochs SELECT * FROM work_adapter_epochs LIMIT 1",
    ] {
        assert!(raw.execute(sql, []).is_err(), "{sql}");
    }
}

#[test]
fn unauthenticated_caller_or_missing_clock_records_nothing() {
    let mut env = Env::new(false);
    let (rid, corr) = (id("5"), id("8"));
    let act = env.req_act(&rid, &corr);
    // Not the pinned runtime Witness.
    let stranger = Env::new(false);
    assert!(matches!(
        env.store
            .work_adapter_act(SURFACE, &witness_of(&stranger.w), &act, &now()),
        Err(Error::Denied)
    ));
    // Missing adapter/Unix/logical clocks deny without a record.
    let w = witness_of(&env.w);
    for n in [
        AdapterNow {
            adapter_us: None,
            ..now()
        },
        AdapterNow {
            work: WorkClock {
                unix_s: None,
                ..now().work
            },
            ..now()
        },
        AdapterNow {
            work: WorkClock {
                logical_us: None,
                ..now().work
            },
            ..now()
        },
    ] {
        assert!(matches!(
            env.store.work_adapter_act(SURFACE, &w, &act, &n),
            Err(Error::Denied)
        ));
    }
    // Revoked Authority at admission is a semantic refusal (retained).
    env.authority.revoke_peer(env.w.hub).unwrap();
    assert!(
        env.store
            .work_adapter_action(&env.face, &rid)
            .unwrap()
            .is_none()
    );
    let out = env.go(&act).unwrap();
    assert!(!out.accepted);
    assert!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .is_none()
    );
    // Coglet in the envelope must be the surface's bound coglet.
    let mut forged = env.req_act(&id("6"), &id("9"));
    forged["action"]["coglet"] = json!(env.owner);
    assert!(matches!(env.go(&forged), Err(Error::Denied)));
}

#[test]
fn cancel_is_atomic_and_disclosure_rechecks_current_witness_with_original_correlation() {
    let mut env = Env::new(false);
    let (rid, corr) = (id("5"), id("8"));
    assert!(env.go(&env.req_act(&rid, &corr)).unwrap().accepted);
    // A report cannot be disclosed before a terminal exists.
    let w = witness_of(&env.w);
    assert!(
        env.store
            .work_adapter_disclose_report(SURFACE, &w, &rid, true, &now())
            .is_err()
    );
    let (cid, ccorr) = (id("6"), id("9"));
    let cancel = env.cancel_act(&rid, &cid, &ccorr);
    // Cancel mutation and its receipt also roll back together on audit failure.
    let raw = env.raw();
    raw.execute_batch("CREATE TRIGGER fail_cancel_receipt BEFORE INSERT ON audit WHEN NEW.record LIKE '%work_adapter.act%' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    assert!(env.go(&cancel).is_err());
    assert_eq!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    assert!(
        env.store
            .work_adapter_action(&env.face, &cid)
            .unwrap()
            .is_none()
    );
    raw.execute_batch("DROP TRIGGER fail_cancel_receipt")
        .unwrap();
    let out = env.go(&cancel).unwrap();
    assert!(out.accepted);
    assert_eq!(out.state.as_deref(), Some("terminal"));
    env.reopen();
    // Exact cancel retry replays; it does not fence/cancel twice.
    let audit = env.store.audit().unwrap();
    let r = env.go(&cancel).unwrap();
    assert!(r.replayed);
    assert_eq!(env.store.audit().unwrap(), audit);
    // Disclosure carries the ORIGINAL request correlation, not the cancel's.
    let (c, report) = env
        .store
        .work_adapter_disclose_report(SURFACE, &w, &rid, true, &now())
        .unwrap();
    assert_eq!(c, corr);
    assert_eq!(report["status"], "cancelled");
    // Another surface, a wrong witness or an expired epoch cannot disclose.
    env.pin(SURFACE2, 1);
    assert!(matches!(
        env.store
            .work_adapter_disclose_report(SURFACE2, &w, &rid, true, &now()),
        Err(Error::Denied)
    ));
    assert!(matches!(
        env.store
            .work_adapter_disclose_report(SURFACE, &w, &rid, true, &now_of(EXPIRES, 100)),
        Err(Error::Denied)
    ));
    // Current Authority is re-checked: after revocation disclosure is denied
    // while the retained receipts remain replayable (lookup-only).
    env.authority.revoke_peer(env.w.hub).unwrap();
    assert!(
        env.store
            .work_adapter_disclose_report(SURFACE, &w, &rid, true, &now())
            .is_err()
    );
    assert!(env.go(&cancel).unwrap().replayed);
    // A cancel whose tuple differs from the admitted request is a retained refusal.
    let mut env2 = Env::new(false);
    let rid2 = id("5");
    assert!(env2.go(&env2.req_act(&rid2, &id("8"))).unwrap().accepted);
    let mut c = env2.cancel_act(&rid2, &id("6"), &id("9"));
    c["action"]["args"]["turn"] = json!("22".repeat(16));
    assert!(!env2.go(&c).unwrap().accepted);
    assert_eq!(
        env2.store
            .work_router_state(WorkRole::Origin, &rid2)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
}

#[test]
fn epoch_rotation_does_not_borrow_still_current_original_witness_for_disclosure() {
    let mut env = Env::new(false);
    let rid = id("5");
    assert!(env.go(&env.req_act(&rid, &id("8"))).unwrap().accepted);
    assert!(
        env.go(&env.cancel_act(&rid, &id("6"), &id("9")))
            .unwrap()
            .accepted
    );
    let mut writer = Store::open(&env.path).unwrap();
    let mut next = env.epoch(SURFACE, 2);
    next.witness.generation += 1;
    writer.work_adapter_pin_epoch(&next).unwrap();
    let w = witness_of(&env.w);
    // The original Witness is still current in Authority and can use the
    // legacy trusted-local report API. It is no longer this adapter's pin.
    assert_eq!(
        env.store
            .work_router_take_report(&w, &rid, true, &now().work)
            .unwrap()["status"],
        "cancelled"
    );
    let before = env.store.audit().unwrap();
    assert!(matches!(
        env.store
            .work_adapter_disclose_report(SURFACE, &w, &rid, true, &now()),
        Err(Error::Denied)
    ));
    assert_eq!(env.store.audit().unwrap(), before);
    // Metadata replay remains distinct from current disclosure authority.
    assert!(env.go(&env.req_act(&rid, &id("8"))).unwrap().replayed);
}

#[test]
fn private_links_are_refused_and_the_ledger_is_finite() {
    let mut env = Env::new(true);
    let rid = id("5");
    let out = env.go(&env.req_act(&rid, &id("8"))).unwrap();
    assert!(!out.accepted && out.receipt["error"]["code"] == "permission_denied");
    assert!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .is_none()
    );

    let mut env = Env::new(false);
    {
        // Fill the immutable ledger to its bound with raw rows.
        let raw = env.raw();
        let tx = raw.unchecked_transaction().unwrap();
        for n in 0..MAX_ACTIONS {
            tx.execute(
                "INSERT INTO work_adapter_actions VALUES(?1,?2,?3,1,'intent.cancel','c','{}','d','w',0,'{}',NULL)",
                rusqlite::params![env.owner, format!("{n:032x}"), SURFACE],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let rid = id("5");
    let act = env.req_act(&rid, &id("8"));
    assert!(matches!(env.go(&act), Err(Error::Full)));
    assert!(
        env.store
            .work_adapter_action(&env.face, &rid)
            .unwrap()
            .is_none()
    );
    assert!(
        env.store
            .work_router_state(WorkRole::Origin, &rid)
            .unwrap()
            .is_none()
    );
}
