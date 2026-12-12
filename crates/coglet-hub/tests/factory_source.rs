//! Real compiled Factory + authenticated local admission + loopback Aurora.
//! Synthetic source only; no hosted provider, native build or promotion claims.
#![cfg(feature = "factory-source")]
#![allow(dead_code, unused_imports)]
extern crate coglet_types_current as coglet_types;
include!("../../coglet-runtime/tests/support/factory_database.rs");
#[path = "factory_source/build.rs"]
mod candidate_build;
#[path = "../../coglet-runtime/tests/factory_tickets/mod.rs"]
mod driver;
#[path = "factory_source/wire.rs"]
mod wire;
use coglet_hub::{
    Store,
    build::operator::{
        AuthorityEpoch, FactoryDeployment, FactorySourceDispatcher, FactorySourcePin,
        LocalFactoryGuest,
    },
};
use coglet_worker_control::{AuroraWorker, WorkerJob, WorkerStatus};
use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
struct Fixture {
    root: tempfile::TempDir,
    factory: driver::TicketFactory,
    job: WorkerJob,
    peer: tokio::net::UnixStream,
    remote_peer: tokio::net::UnixStream,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("source")).unwrap();
        std::fs::write(root.path().join("source/skill.txt"), b"synthetic old rule").unwrap();
        let start = now();
        let job = WorkerJob::from_admitted(json!({"ticket":"f7".repeat(16),"revision":1,
            "target":C,"base":"a".repeat(64),"source":{"repo":"synthetic:fixture","revision":"b".repeat(64)},
            "goal":"repair synthetic rule","acceptance":["synthetic rule regression"],"edit_paths":["skill.txt"],
            "admitted_unix_ms":start,"deadline_unix_ms":start+300_000,"spend_microunits":100,"currency":"USD"})).unwrap();
        let (peer, remote_peer) = tokio::net::UnixStream::pair().unwrap();
        Self {
            root,
            factory: driver::TicketFactory::new(),
            job,
            peer,
            remote_peer,
        }
    }
    fn store(&self) -> Store {
        Store::open(self.root.path().join("kernel.db")).unwrap()
    }
    fn pin(&self, worker: &AuroraWorker) -> FactorySourcePin {
        let (manifest, code) = self.factory.deployment();
        let source = BTreeMap::from([("skill.txt", hex::encode(b"synthetic old rule"))]);
        FactorySourcePin {
            worker_destination: worker.destination_identity(),
            uid: self.peer.peer_cred().unwrap().uid(),
            job: self.job.clone(),
            deployment: FactoryDeployment {
                manifest,
                code,
                source: self.factory.owner.clone(),
            },
            logical_expires_at: 60_000,
            source_root: self.root.path().join("source"),
            disclosure_sha256: hash(&serde_json::to_vec(&source).unwrap()),
        }
    }
    fn dispatcher(&self, store: &mut Store, pin: FactorySourcePin) -> FactorySourceDispatcher {
        let epoch = Arc::new(AuthorityEpoch::open(store, "source-fixture").unwrap());
        FactorySourceDispatcher::provision(store, pin, SigningKey::from_bytes(&[62; 32]), epoch)
            .unwrap()
    }
    fn run(
        &mut self,
        store: &mut Store,
        dispatcher: &FactorySourceDispatcher,
        worker: &AuroraWorker,
    ) -> coglet_hub::Result<WorkerStatus> {
        let (manifest, code) = self.factory.deployment();
        let deployment = FactoryDeployment {
            manifest,
            code,
            source: self.factory.owner.clone(),
        };
        let peer = &self.peer;
        let job = self.job.value().clone();
        self.factory.host(|runtime, db, catalog, grants| {
            dispatcher.run(
                store,
                peer,
                &job,
                &mut LocalFactoryGuest {
                    runtime,
                    db,
                    catalog,
                    grants,
                    deployment: &deployment,
                    engine: &Wamr::interpreter().allow_db(),
                    inbox_actor: &format!("hub:{}", "a".repeat(64)),
                    runtime_bytes: 32 * 1024 * 1024,
                    stack_bytes: 65_536,
                },
                worker,
            )
        })
    }
}

#[tokio::test]
async fn original_source_admission_guest_dispatch_and_reopen_retain_exact_disclosure() {
    tokio::task::spawn_blocking(|| {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let mut f = Fixture::new();
        let server = wire::Server::new();
        let mut store = f.store();
        let dispatcher = f.dispatcher(&mut store, f.pin(&server.worker()));
        assert_eq!(
            f.run(&mut store, &dispatcher, &server.worker()).unwrap(),
            WorkerStatus::Pending
        );
        let initial = server.card();
        let envelope = initial["metadata"]["factory_source_grant"].clone();
        coglet_worker_control::SignedSourceJob::verify(
            f.job.clone(),
            envelope.clone(),
            &SigningKey::from_bytes(&[62; 32]).verifying_key().to_bytes(),
        )
        .unwrap();
        assert_eq!(
            envelope["grant"]["source_files"],
            json!({"/code/skill.txt":hex::encode(b"synthetic old rule")})
        );
        // Both Store and guest Runtime/DB handles are reopened; the source path
        let (manifest, code) = f.factory.deployment();
        let inbox_before = f.factory.committed(|runtime, db| {
            runtime
                .database_application_inbox(db, &manifest, &code)
                .unwrap()
                .2
        });
        // Recovery keeps the same immutable input inventory.
        // can disappear. Recovery must retain the original signed bytes.
        drop(dispatcher);
        drop(store);
        std::fs::remove_file(f.root.path().join("source/skill.txt")).unwrap();
        let mut store = f.store();
        let dispatcher = f.dispatcher(&mut store, f.pin(&server.worker()));
        server.finish(&f.job);
        let WorkerStatus::Candidate(candidate) =
            f.run(&mut store, &dispatcher, &server.worker()).unwrap()
        else {
            panic!("candidate missing")
        };
        assert_eq!(
            candidate.files["/code/skill.txt"],
            Some(b"synthetic fixed rule".to_vec())
        );
        assert_eq!(server.posts(), 1);
        assert_eq!(server.card()["metadata"]["factory_source_grant"], envelope);
        let inbox_after = f.factory.committed(|runtime, db| {
            runtime
                .database_application_inbox(db, &manifest, &code)
                .unwrap()
                .2
        });
        assert_eq!(
            inbox_after, inbox_before,
            "poll/reopen must not grow the immutable inbox"
        );
        let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
        let raw: String = db
            .query_row("SELECT record FROM factory_source_admissions_v1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let saved: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(saved["outstanding_microunits"], 100);
        assert_eq!(saved["settled_microunits"], 0);
        assert!(
            db.execute("DELETE FROM factory_source_admissions_v1", [])
                .is_err()
        );
        assert!(
            db.execute(
                "UPDATE factory_source_admissions_v1 SET binding='changed'",
                []
            )
            .is_err()
        );
        let record = f.factory.committed(|_, db| {
            db.factory_ticket_current(&f.factory.owner, f.job.value()["ticket"].as_str().unwrap())
                .unwrap()
        });
        assert_eq!(
            serde_json::from_str::<Value>(&record).unwrap()["state"],
            "building",
            "untrusted candidate never marks done/trial/promoted"
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn source_admission_refuses_foreign_peer_request_disclosure_and_revoked_guest_before_http() {
    tokio::task::spawn_blocking(|| {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        for case in ["uid", "request", "source", "revoked", "expired"] {
            let mut f = Fixture::new();
            let server = wire::Server::new();
            let mut store = f.store();
            let mut pin = f.pin(&server.worker());
            if case == "uid" {
                pin.uid = pin.uid.wrapping_add(1);
            }
            if case == "source" {
                std::fs::write(f.root.path().join("source/skill.txt"), b"not approved").unwrap();
            }
            if case == "revoked" {
                f.factory.revoke_source_policy();
            }
            if case == "expired" {
                f.factory.advance_to(60_000);
                f.factory.command(&"f8".repeat(16),json!({"op":"submit","request":{
                    "target":C,"base":"a".repeat(64),"goal":"advance committed fixture clock","expires_at":120_000}}));
            }
            let dispatcher = f.dispatcher(&mut store, pin);
            if case == "request" {
                let mut changed = f.job.value().clone();
                changed["goal"] = json!("unapproved goal");
                f.job = WorkerJob::from_admitted(changed).unwrap();
            }
            assert!(
                f.run(&mut store, &dispatcher, &server.worker()).is_err(),
                "{case}"
            );
            assert_eq!(server.requests(), 0, "{case} must refuse before GET/POST");
            let db = rusqlite::Connection::open(f.root.path().join("kernel.db")).unwrap();
            let count: i64 = db
                .query_row(
                    "SELECT count(*) FROM factory_source_admissions_v1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{case}: no reservation/disclosure");
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn source_admission_lost_create_reconciles_without_regrant_and_changed_pin_refuses() {
    tokio::task::spawn_blocking(|| {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let mut f = Fixture::new();
        let server = wire::Server::new();
        let mut store = f.store();
        let dispatcher = f.dispatcher(&mut store, f.pin(&server.worker()));
        server.lose_create();
        assert!(matches!(
            f.run(&mut store, &dispatcher, &server.worker()),
            Err(coglet_hub::Error::Unavailable)
        ));
        assert_eq!(server.posts(), 1);
        let other = wire::Server::new();
        assert!(f.run(&mut store, &dispatcher, &other.worker()).is_err());
        let redirected = f.dispatcher(&mut store, f.pin(&other.worker()));
        assert!(f.run(&mut store, &redirected, &other.worker()).is_err());
        assert_eq!(
            other.requests(),
            0,
            "original reservation must not enter another CP namespace"
        );
        drop(dispatcher);
        drop(store);
        let mut store = f.store();
        let dispatcher = f.dispatcher(&mut store, f.pin(&server.worker()));
        assert_eq!(
            f.run(&mut store, &dispatcher, &server.worker()).unwrap(),
            WorkerStatus::Pending
        );
        let mut pin = f.pin(&server.worker());
        pin.disclosure_sha256 = "e".repeat(64);
        let changed = f.dispatcher(&mut store, pin);
        let before = server.requests();
        assert!(f.run(&mut store, &changed, &server.worker()).is_err());
        assert_eq!(server.requests(), before);
        assert_eq!(server.posts(), 1);
        f.factory.revoke_source_policy();
        assert!(f.run(&mut store, &dispatcher, &server.worker()).is_err());
        assert_eq!(server.requests(), before);
    })
    .await
    .unwrap();
}
