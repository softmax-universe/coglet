//! ADR-0038 runtime binding/fence tests against the real `DeviceHandler` and
//! real per-target WALs. These cover the runtime half only; they are not the
//! authenticated manage-path or router-saga acceptance tests the ADR lists.
use super::*;
use coglet_proto::private_ownership::{Ack, Commit, Preparation, Terms};
use iroh::SecretKey;
use std::time::Duration;

fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}
fn coglet(n: u8) -> String {
    format!("coglet:{}", key(n).public())
}
fn source() -> String {
    format!("surface:{}", key(70).public())
}
fn actors(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|a| (*a).to_owned()).collect()
}
fn kinds(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| (*k).to_owned()).collect()
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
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
    setup
}

struct Host {
    dir: tempfile::TempDir,
    hub: SecretKey,
    key: SecretKey,
    /// (coglet, delegation generation)
    targets: Vec<(String, u64)>,
    handler: Option<DeviceHandler>,
}

impl Host {
    /// Creates each target's WAL first (an "installed" coglet fixture), then
    /// opens the real handler over it.
    fn new(hub: &SecretKey, device: u8, targets: &[(String, u64)]) -> Self {
        let mut host = Self {
            dir: tempfile::tempdir().unwrap(),
            hub: hub.clone(),
            key: key(device),
            targets: targets.to_vec(),
            handler: None,
        };
        for (target, _) in targets {
            let path = host
                .dir
                .path()
                .join("wal")
                .join(digest(target.as_bytes()))
                .join("state.wal");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            drop(RuntimeService::open(&path, &setup(), QUEUE).unwrap());
        }
        host.handler = Some(host.open());
        host
    }
    fn open(&self) -> DeviceHandler {
        let config = DeviceConfig {
            hub: self.hub.public(),
            device: self.key.public(),
            wal_root: self.dir.path().join("wal"),
            quarantine: self.dir.path().join("quarantine"),
            catalog: json!([]),
            grants: json!({"coglet":"x","operations":[],"resources":[]}),
            kill_switch: None,
            targets: self
                .targets
                .iter()
                .map(|(t, generation)| {
                    (
                        t.clone(),
                        TargetPin {
                            trace_archive: None,
                            manage: ManageLimits::default(),
                            grant_generation: 7,
                            delegation_generation: *generation,
                            native_schedule: None,
                        },
                    )
                })
                .collect(),
            adapter: None,
            profile: None,
        };
        DeviceHandler::new(
            config,
            Authority::open(self.dir.path().join("authority.db")).unwrap(),
            self.dir.path().join("no-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap()
    }
    fn h(&self) -> &DeviceHandler {
        self.handler.as_ref().unwrap()
    }
    /// Full process-style restart over the same WAL directory.
    async fn restart(&mut self) {
        self.handler = None;
        tokio::time::sleep(Duration::from_millis(400)).await;
        self.handler = Some(self.open());
    }
    fn permit(&self, target: &str, kind: &str, actor: &str) -> Result<PrivateExportPermit> {
        let handler = self.h().clone();
        let (t, k, a) = (target.to_owned(), kind.to_owned(), actor.to_owned());
        handler.authorize_private_export(&t, &source(), &k, &a)
    }
    async fn status(&self, target: &str) -> Option<PrivateStatus> {
        self.h().private_status(target, &source()).await.unwrap()
    }
}

#[allow(clippy::too_many_arguments)]
fn terms(
    hub: &SecretKey,
    old: (&Host, &str),
    new: (&Host, &str),
    epochs: (u64, u64),
    id: &str,
    event_kinds: &[&str],
) -> Terms {
    let generation =
        |host: &Host, target: &str| host.targets.iter().find(|(t, _)| t == target).unwrap().1;
    Terms {
        router: hub.public().to_string(),
        source: source(),
        transfer_id: id.repeat(16),
        old_coglet: old.1.into(),
        new_coglet: new.1.into(),
        old_runtime: old.0.key.public().to_string(),
        new_runtime: new.0.key.public().to_string(),
        old_delegation_generation: generation(old.0, old.1),
        new_delegation_generation: generation(new.0, new.1),
        old_epoch: epochs.0,
        new_epoch: epochs.1,
        event_kinds: kinds(event_kinds),
    }
}

fn sign_prep(hub: &SecretKey, terms: Terms) -> Preparation {
    Preparation::sign(terms, hub).unwrap()
}

fn denied<T: std::fmt::Debug>(result: Result<T>) {
    let error = result.unwrap_err();
    assert!(
        error == "permission_denied" || error.starts_with("conflict") || error == "unavailable",
        "unexpected refusal detail: {error}"
    );
}

#[tokio::test]
async fn export_is_denied_until_explicitly_provisioned_and_exact_afterwards() {
    let hub = key(1);
    let (a, b) = (coglet(10), coglet(11));
    let host = Host::new(&hub, 2, &[(a.clone(), 9), (b.clone(), 4)]);
    // Absent binding: nothing leaks, not even through a "provisioned" neighbour.
    denied(host.permit(&a, "speech.start", "alice"));
    assert!(host.status(&a).await.is_none());
    // Unknown target and uninstalled target are the same uniform refusal.
    denied(host.permit(&coglet(99), "speech.start", "alice"));
    assert_eq!(
        host.h()
            .provision_private_owner(
                &coglet(99),
                &source(),
                kinds(&["speech.start"]),
                actors(&[])
            )
            .await
            .unwrap_err(),
        "permission_denied"
    );
    // Malformed provisioning (wildcard, unsorted, bad source) is refused.
    for bad in [
        kinds(&["speech.*"]),
        kinds(&["speech.start", "speech.end"]),
        kinds(&[]),
        kinds(&["game.move"]),
    ] {
        assert!(
            host.h()
                .provision_private_owner(&a, &source(), bad, actors(&["alice"]))
                .await
                .is_err()
        );
    }
    assert!(
        host.h()
            .provision_private_owner(&a, "surface:xyz", kinds(&["speech.end"]), actors(&[]))
            .await
            .is_err()
    );
    assert!(host.status(&a).await.is_none());

    host.h()
        .provision_private_owner(
            &a,
            &source(),
            kinds(&["speech.end", "speech.start"]),
            actors(&["alice"]),
        )
        .await
        .unwrap();
    // Identical retry is a no-op; a different provisioning cannot overwrite.
    host.h()
        .provision_private_owner(
            &a,
            &source(),
            kinds(&["speech.end", "speech.start"]),
            actors(&["alice"]),
        )
        .await
        .unwrap();
    assert!(
        host.h()
            .provision_private_observer(&a, &source(), 1)
            .await
            .is_err()
    );
    assert!(
        host.h()
            .provision_private_owner(&a, &source(), kinds(&["speech.end"]), actors(&["alice"]))
            .await
            .is_err()
    );

    let permit = host.permit(&a, "speech.start", "alice").unwrap();
    assert_eq!(
        (permit.epoch(), permit.target(), permit.kind()),
        (1, a.as_str(), "speech.start")
    );
    host.h().recheck_private_export(&permit).unwrap();
    drop(permit);
    // Exact actor, kind, source and target; nothing implied by other bindings.
    denied(host.permit(&a, "speech.start", "mallory"));
    denied(host.permit(&a, "speech.partial", "alice"));
    denied(host.permit(&b, "speech.start", "alice"));
    assert!(
        host.h()
            .authorize_private_export(
                &a,
                &format!("surface:{}", key(71).public()),
                "speech.start",
                "alice"
            )
            .is_err()
    );
    // Actor binding requires the exact current epoch, and can be revoked.
    assert!(
        host.h()
            .bind_private_actor(&a, &source(), 2, "bob")
            .await
            .is_err()
    );
    host.h()
        .bind_private_actor(&a, &source(), 1, "bob")
        .await
        .unwrap();
    host.permit(&a, "speech.end", "bob").unwrap();
    host.h()
        .unbind_private_actor(&a, &source(), "bob")
        .await
        .unwrap();
    denied(host.permit(&a, "speech.end", "bob"));
}

#[tokio::test]
async fn two_runtime_transfer_fences_activates_new_owner_and_blocks_replay() {
    let hub = key(1);
    let (a, b) = (coglet(10), coglet(11));
    let old = Host::new(&hub, 2, &[(a.clone(), 9)]);
    let new = Host::new(&hub, 3, &[(b.clone(), 4)]);
    old.h()
        .provision_private_owner(
            &a,
            &source(),
            kinds(&["speech.end", "speech.start"]),
            actors(&["alice"]),
        )
        .await
        .unwrap();
    new.h()
        .provision_private_observer(&b, &source(), 1)
        .await
        .unwrap();
    old.permit(&a, "speech.start", "alice").unwrap();

    let prep = sign_prep(
        &hub,
        terms(&hub, (&old, &a), (&new, &b), (1, 2), "ab", &["speech.end"]),
    );
    let ack_old = old
        .h()
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    // Old owner is fenced immediately and stays so; the new one is not yet live.
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Fenced);
    denied(old.permit(&a, "speech.start", "alice"));
    denied(new.permit(&b, "speech.end", "alice"));
    // Identical retry returns the retained ack bytes; nothing changes.
    let again = old
        .h()
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    assert_eq!(again.encode(), ack_old.encode());
    // Wrong participant/key cannot acknowledge for this runtime.
    denied(new.h().prepare_private_transfer(&prep, &old.key).await);

    let ack_new = new
        .h()
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    assert_eq!(new.status(&b).await.unwrap().state, PrivateState::Fenced);
    let commit = Commit::sign(&prep, &[ack_new.clone(), ack_old.clone()], &hub).unwrap();

    // New owner at the new epoch with ONLY the transferred kinds, and no actor
    // until one is bound explicitly and locally.
    new.h().commit_private_transfer(&commit).await.unwrap();
    let status = new.status(&b).await.unwrap();
    assert_eq!((status.epoch, status.state), (2, PrivateState::Owner));
    assert_eq!(status.kinds, kinds(&["speech.end"]));
    assert!(status.actors.is_empty());
    denied(new.permit(&b, "speech.end", "alice"));
    assert!(
        new.h()
            .bind_private_actor(&b, &source(), 1, "alice")
            .await
            .is_err()
    );
    new.h()
        .bind_private_actor(&b, &source(), 2, "alice")
        .await
        .unwrap();
    new.permit(&b, "speech.end", "alice").unwrap();
    // Omitted kinds become unavailable, not retained by anyone.
    denied(new.permit(&b, "speech.start", "alice"));
    // The old owner is still fenced until its own commit, then a tombstone.
    denied(old.permit(&a, "speech.end", "alice"));
    old.h().commit_private_transfer(&commit).await.unwrap();
    let status = old.status(&a).await.unwrap();
    assert_eq!((status.epoch, status.state), (2, PrivateState::Revoked));
    denied(old.permit(&a, "speech.end", "alice"));
    // Identical commit retry is a no-op; completed preparation cannot rerun.
    old.h().commit_private_transfer(&commit).await.unwrap();
    new.h().commit_private_transfer(&commit).await.unwrap();
    assert_eq!(new.status(&b).await.unwrap().epoch, 2);
    denied(old.h().prepare_private_transfer(&prep, &old.key).await);
    denied(new.h().prepare_private_transfer(&prep, &new.key).await);
    // Old owner cannot be re-provisioned over its tombstone.
    assert!(
        old.h()
            .provision_private_owner(&a, &source(), kinds(&["speech.end"]), actors(&["alice"]))
            .await
            .is_err()
    );

    // B -> A uses a higher epoch; old A -> B epoch artifacts stay dead (A->B->A).
    let back = sign_prep(
        &hub,
        terms(&hub, (&new, &b), (&old, &a), (2, 3), "cd", &["speech.end"]),
    );
    let stale = sign_prep(
        &hub,
        terms(&hub, (&old, &a), (&new, &b), (1, 2), "ef", &["speech.end"]),
    );
    denied(old.h().prepare_private_transfer(&stale, &old.key).await);
    denied(new.h().prepare_private_transfer(&stale, &new.key).await);
    let ack_b = new
        .h()
        .prepare_private_transfer(&back, &new.key)
        .await
        .unwrap();
    let ack_a = old
        .h()
        .prepare_private_transfer(&back, &old.key)
        .await
        .unwrap();
    let commit = Commit::sign(&back, &[ack_a, ack_b], &hub).unwrap();
    old.h().commit_private_transfer(&commit).await.unwrap();
    new.h().commit_private_transfer(&commit).await.unwrap();
    assert_eq!(old.status(&a).await.unwrap().epoch, 3);
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Owner);
    assert_eq!(new.status(&b).await.unwrap().state, PrivateState::Revoked);
    denied(new.permit(&b, "speech.end", "alice"));
}

#[tokio::test]
async fn prepare_waits_for_in_flight_publication_and_fence_survives_cancellation() {
    let hub = key(1);
    let (a, b) = (coglet(10), coglet(11));
    let host = Host::new(&hub, 2, &[(a.clone(), 9), (b.clone(), 4)]);
    host.h()
        .provision_private_owner(&a, &source(), kinds(&["speech.end"]), actors(&["alice"]))
        .await
        .unwrap();
    host.h()
        .provision_private_observer(&b, &source(), 1)
        .await
        .unwrap();
    let held = host.permit(&a, "speech.end", "alice").unwrap();
    let prep = sign_prep(
        &hub,
        terms(
            &hub,
            (&host, &a),
            (&host, &b),
            (1, 2),
            "ab",
            &["speech.end"],
        ),
    );
    // An in-flight publication keeps the ack from being signed...
    let pending = tokio::time::timeout(
        Duration::from_millis(300),
        host.h().prepare_private_transfer(&prep, &host.key),
    )
    .await;
    assert!(
        pending.is_err(),
        "ack signed while a publication was in flight"
    );
    // ...but the durable fence is already in force: new permits and the held
    // permit's final recheck are refused, even though the caller was cancelled.
    assert_eq!(host.status(&a).await.unwrap().state, PrivateState::Fenced);
    // Inspect the actual retained control state, not merely the timeout's
    // return value: an acknowledgment must not even be signed/retained yet.
    for target in [&a, &b] {
        let service = host
            .h()
            .inner
            .services
            .lock()
            .unwrap()
            .get(target)
            .unwrap()
            .clone();
        let locked = service.lock().unwrap();
        let pending = locked
            .private_binding(&source())
            .unwrap()
            .pending
            .as_ref()
            .unwrap();
        assert!(
            pending.ack.is_none() && pending.ack_digest.is_none(),
            "ack artifact existed before the publication fence drained"
        );
    }
    denied(host.permit(&a, "speech.end", "alice"));
    denied(host.h().recheck_private_export(&held));
    drop(held);
    let ack = host
        .h()
        .prepare_private_transfer(&prep, &host.key)
        .await
        .unwrap();
    // One shared runtime acknowledges once and fences both local targets.
    assert_eq!(host.status(&b).await.unwrap().state, PrivateState::Fenced);
    let commit = Commit::sign(&prep, &[ack], &hub).unwrap();
    host.h().commit_private_transfer(&commit).await.unwrap();
    assert_eq!(host.status(&a).await.unwrap().state, PrivateState::Revoked);
    let new = host.status(&b).await.unwrap();
    assert_eq!((new.state, new.epoch), (PrivateState::Owner, 2));
}

#[tokio::test]
async fn restart_retains_fence_and_binding_without_startup_fallback() {
    let hub = key(1);
    let (a, b) = (coglet(10), coglet(11));
    let mut old = Host::new(&hub, 2, &[(a.clone(), 9)]);
    let mut new = Host::new(&hub, 3, &[(b.clone(), 4)]);
    old.h()
        .provision_private_owner(&a, &source(), kinds(&["speech.end"]), actors(&["alice"]))
        .await
        .unwrap();
    new.h()
        .provision_private_observer(&b, &source(), 1)
        .await
        .unwrap();
    // Provisioning alone survives restart (durable, not config-derived).
    old.restart().await;
    old.permit(&a, "speech.end", "alice").unwrap();

    let prep = sign_prep(
        &hub,
        terms(&hub, (&old, &a), (&new, &b), (1, 2), "ab", &["speech.end"]),
    );
    let ack_old = old
        .h()
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    let ack_new = new
        .h()
        .prepare_private_transfer(&prep, &new.key)
        .await
        .unwrap();
    old.restart().await;
    new.restart().await;
    // Both owners stay unavailable after restart; retry returns the same ack.
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Fenced);
    assert_eq!(new.status(&b).await.unwrap().state, PrivateState::Fenced);
    denied(old.permit(&a, "speech.end", "alice"));
    denied(new.permit(&b, "speech.end", "alice"));
    let retry = old
        .h()
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    assert_eq!(retry.encode(), ack_old.encode());

    let commit = Commit::sign(&prep, &[ack_old, ack_new], &hub).unwrap();
    new.h().commit_private_transfer(&commit).await.unwrap();
    old.h().commit_private_transfer(&commit).await.unwrap();
    old.restart().await;
    new.restart().await;
    // The old owner never regains authority from its startup pin; the new
    // owner's activation survives but still needs a fresh local actor binding.
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Revoked);
    denied(old.permit(&a, "speech.end", "alice"));
    new.h()
        .bind_private_actor(&b, &source(), 2, "alice")
        .await
        .unwrap();
    new.restart().await;
    new.permit(&b, "speech.end", "alice").unwrap();
}

#[tokio::test]
async fn artifacts_not_bound_to_local_pins_and_state_are_refused_without_effects() {
    let hub = key(1);
    let (a, b, c) = (coglet(10), coglet(11), coglet(12));
    let old = Host::new(&hub, 2, &[(a.clone(), 9)]);
    let new = Host::new(&hub, 3, &[(b.clone(), 4), (c.clone(), 5)]);
    old.h()
        .provision_private_owner(
            &a,
            &source(),
            kinds(&["speech.end", "speech.start"]),
            actors(&["alice"]),
        )
        .await
        .unwrap();
    new.h()
        .provision_private_observer(&b, &source(), 1)
        .await
        .unwrap();
    let good = terms(&hub, (&old, &a), (&new, &b), (1, 2), "ab", &["speech.end"]);

    // A router the runtime does not pin cannot fence anyone.
    let rogue = key(9);
    let mut other = good.clone();
    other.router = rogue.public().to_string();
    denied(
        old.h()
            .prepare_private_transfer(&sign_prep(&rogue, other), &old.key)
            .await,
    );
    // Wrong delegation generation, unpinned target, non-participant runtime.
    let mut stale_generation = good.clone();
    stale_generation.old_delegation_generation = 8;
    denied(
        old.h()
            .prepare_private_transfer(&sign_prep(&hub, stale_generation), &old.key)
            .await,
    );
    let mut unpinned = good.clone();
    unpinned.new_coglet = coglet(77);
    denied(
        new.h()
            .prepare_private_transfer(&sign_prep(&hub, unpinned), &new.key)
            .await,
    );
    let stranger = Host::new(&hub, 4, &[(coglet(13), 1)]);
    denied(
        stranger
            .h()
            .prepare_private_transfer(&sign_prep(&hub, good.clone()), &stranger.key)
            .await,
    );
    // Stale old epoch, kinds outside the old owner's set, unprovisioned new
    // owner (c has no pin for the source at all).
    let mut stale_epoch = good.clone();
    stale_epoch.old_epoch = 2;
    stale_epoch.new_epoch = 3;
    denied(
        old.h()
            .prepare_private_transfer(&sign_prep(&hub, stale_epoch), &old.key)
            .await,
    );
    let mut foreign_kind = good.clone();
    foreign_kind.event_kinds = kinds(&["speech.partial"]);
    denied(
        old.h()
            .prepare_private_transfer(&sign_prep(&hub, foreign_kind), &old.key)
            .await,
    );
    let mut absent_new = good.clone();
    absent_new.new_coglet = c.clone();
    absent_new.new_delegation_generation = 5;
    denied(
        new.h()
            .prepare_private_transfer(&sign_prep(&hub, absent_new), &new.key)
            .await,
    );
    // None of the refusals left a fence.
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Owner);
    assert_eq!(new.status(&b).await.unwrap().state, PrivateState::Observer);
    old.permit(&a, "speech.start", "alice").unwrap();

    // A commit for a transfer never prepared here activates nothing.
    let prep = sign_prep(&hub, good.clone());
    let ack_old = Ack::sign(&prep, &old.key).unwrap();
    let ack_new = Ack::sign(&prep, &new.key).unwrap();
    let premature = Commit::sign(&prep, &[ack_old, ack_new], &hub).unwrap();
    denied(new.h().commit_private_transfer(&premature).await);
    denied(old.h().commit_private_transfer(&premature).await);
    assert_eq!(new.status(&b).await.unwrap().state, PrivateState::Observer);

    // A second transfer while one is pending conflicts; same ID, other bytes too.
    old.h()
        .prepare_private_transfer(&prep, &old.key)
        .await
        .unwrap();
    let other_transfer = sign_prep(
        &hub,
        terms(&hub, (&old, &a), (&new, &b), (1, 3), "cd", &["speech.end"]),
    );
    denied(
        old.h()
            .prepare_private_transfer(&other_transfer, &old.key)
            .await,
    );
    let mut same_id_other_kinds = good.clone();
    same_id_other_kinds.event_kinds = kinds(&["speech.start"]);
    denied(
        old.h()
            .prepare_private_transfer(&sign_prep(&hub, same_id_other_kinds), &old.key)
            .await,
    );
    assert_eq!(old.status(&a).await.unwrap().state, PrivateState::Fenced);
}

#[tokio::test]
async fn binding_lives_in_the_existing_wal_frame_not_a_second_store() {
    let hub = key(1);
    let a = coglet(10);
    let host = Host::new(&hub, 2, &[(a.clone(), 9)]);
    host.h()
        .provision_private_owner(&a, &source(), kinds(&["speech.end"]), actors(&["alice"]))
        .await
        .unwrap();
    let wal_root = host.dir.path().join("wal");
    let mut files = Vec::new();
    let mut stack = vec![wal_root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path.file_name().unwrap().to_owned());
            }
        }
    }
    assert_eq!(files, vec![std::ffi::OsString::from("state.wal")]);
}
