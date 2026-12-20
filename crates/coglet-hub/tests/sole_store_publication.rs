//! Store-owned authority composed with Runtime's debug-only wire scenarios.
#![cfg(feature = "browser-installed-router-tests")]
use coglet_hub::memory_boundary::{self as memory, receiver_publication as gate};
use coglet_proto::authority::{Grant, Scope};
use coglet_runtime::sole_store_publication_scenarios as scenarios;
use std::sync::{Arc, Mutex};
fn authority(
    root: &std::path::Path,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    target: &str,
    source: &str,
    actor: &str,
    clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
) -> (
    Arc<dyn coglet_runtime::ReceiverPublicationAuthority>,
    Box<dyn Fn() + Send + Sync>,
) {
    let mut store = coglet_hub::Store::open(root.join("authority.db")).unwrap();
    let binding = memory::SourceBinding {
        source: "mail-owner".into(),
        target: target.into(),
        owner: target.into(),
        scope: "owner".into(),
        generation: 1,
    };
    let grant = memory::AccessGrant {
        source: binding.clone(),
        actor: actor.into(),
        purpose: memory::Purpose::Query,
        generation: 1,
        expires_unix_s: 900,
    };
    store.memory_bind_source(&binding).unwrap();
    store.memory_provision_grant(&grant, Some(10)).unwrap();
    let witness = memory::Witness {
        hub,
        device,
        target: target.into(),
        scope: Scope {
            actor: actor.into(),
            ticket: None,
        },
        grant: Grant {
            method: "manage.read".into(),
            target: Some(target.into()),
            generation: 7,
            expires: 1000,
        },
        delegation_generation: 9,
    };
    store
        .memory_append_dependencies(
            &witness,
            &memory::Purpose::Query,
            std::slice::from_ref(&binding),
            Some(10),
        )
        .unwrap();
    let store = Arc::new(Mutex::new(store));
    let adapter = gate::StoreReceiverPublicationAuthority::new(
        store.clone(),
        [((source.into(), "mail.snapshot".into(), 1, 0), binding)],
        clock,
    )
    .unwrap();
    (
        Arc::new(adapter),
        Box::new(move || {
            store
                .lock()
                .unwrap()
                .memory_revoke_grant(&grant, 2, Some(10))
                .unwrap();
        }),
    )
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_non_speech_read_and_tail_complete_original_fin() {
    scenarios::sole_store_non_speech_read_and_tail_complete_original_fin(&authority).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_audience_revoke_during_actual_pending_resets_without_poll() {
    scenarios::sole_store_audience_revoke_during_actual_pending_resets_without_poll(&authority)
        .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_held_tail_cursor_cannot_publish_after_audience_revoke() {
    scenarios::sole_store_held_tail_cursor_cannot_publish_after_audience_revoke(&authority).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_public_wal_tail_retains_audience_guard() {
    scenarios::sole_store_public_wal_tail_retains_audience_guard(&authority).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sole_store_audience_revoke_during_observed_fin_wait() {
    scenarios::sole_store_audience_revoke_during_observed_fin_wait(&authority).await;
}
