use super::*;
use coglet_hub::realtime::{LlmRealtimeMinter, MintError, RealtimeMinter, SecretAccess};
use coglet_llm::{
    http::SecretStore,
    realtime_token::{RealtimeProvider, RealtimeTokenConfig},
};
use std::sync::atomic::AtomicUsize;

struct Secrets {
    reads: Arc<AtomicUsize>,
    hold: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
}
impl SecretStore for Secrets {
    fn get(&mut self, _: &str) -> coglet_llm::Result<String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if let Some((arrived, release)) = &self.hold {
            arrived.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(5)).unwrap();
        }

        Ok(KEY.to_owned())
    }
}
fn production(endpoint: &str, secrets: Secrets) -> Arc<dyn RealtimeMinter> {
    let config = RealtimeTokenConfig {
        provider: RealtimeProvider::OpenAiRealtime,
        endpoint: endpoint.to_owned(),
        model: "gpt-realtime".into(),
        voice: None,
        secret_name: "test-only".into(),
        ttl: Duration::from_secs(60),
        timeout: Duration::from_secs(5),
    };
    thread::spawn(move || {
        let mut store = Some(secrets);
        Arc::new(LlmRealtimeMinter::new(vec![config], || Ok(store.take().unwrap())).unwrap())
            as Arc<dyn RealtimeMinter>
    })
    .join()
    .unwrap()
}

// Test-local scheduling boundary, before production's real route mutex. No
// production switch or alternate secret/network implementation is introduced.
struct Entered {
    inner: Arc<dyn RealtimeMinter>,
    entered: mpsc::Sender<()>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
}
impl RealtimeMinter for Entered {
    fn has_route(&self, route: &str) -> bool {
        self.inner.has_route(route)
    }
    fn mint(&self, route: &str, now: u64) -> Result<Value, MintError> {
        self.inner.mint(route, now)
    }
    fn mint_guarded(&self, route: &str, guard: &dyn SecretAccess) -> Result<Value, MintError> {
        self.entered.send(()).unwrap();
        if let Some(rx) = self.release.lock().unwrap().take() {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        self.inner.mint_guarded(route, guard)
    }
}
async fn arrived(rx: mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5)).unwrap())
        .await
        .unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Cut {
    Revoke,
    Replace,
    GrantExpiry,
    Deadline,
    Live,
}
async fn invalidate(f: &Fixture, cut: Cut, deadline: tokio::time::Instant) {
    match cut {
        Cut::Revoke => tokio::time::timeout(Duration::from_secs(1), f.kernel.revoke_peer(f.device))
            .await
            .unwrap()
            .unwrap(),
        Cut::Replace => tokio::time::timeout(Duration::from_secs(1), replace_grant(f))
            .await
            .unwrap(),
        Cut::GrantExpiry => f.clock.store(1000, Ordering::SeqCst),
        Cut::Deadline => tokio::time::sleep_until(deadline).await,
        Cut::Live => f.clock.store(42, Ordering::SeqCst),
    }
}

// Each case has an actually admitted ORIGINAL invocation. The unguarded blocker
// occupies only production's existing route mutex, not either Kernel's custody.
async fn waiting(cut: Cut, route_held: bool) {
    let (provider_tx, provider_rx) = mpsc::channel();
    let (provider_release, provider_go) = mpsc::channel();
    let p = provider(200, token_reply(), Some((provider_tx, provider_go)));
    let reads = Arc::new(AtomicUsize::new(0));
    let inner = production(
        &p.endpoint,
        Secrets {
            reads: reads.clone(),
            hold: None,
        },
    );
    let blocker = if route_held {
        let m = inner.clone();
        let t = tokio::task::spawn_blocking(move || m.mint("openai_realtime", 1));
        arrived(provider_rx).await;
        Some(t)
    } else {
        None
    };
    let (entered_tx, entered_rx) = mpsc::channel();
    let (start, start_rx) = mpsc::channel();
    let m = Arc::new(Entered {
        inner,
        entered: entered_tx,
        release: Mutex::new(Some(start_rx)),
    });
    let f = Arc::new(fixture(Some(m), vec![grant(1, 1000)]).await);
    let c = RequestContext {
        invocation: Default::default(),
        peer: f.device,
        local: f.hub,
        deadline: tokio::time::Instant::now() + Duration::from_millis(500),
    };
    let task = {
        let (f, c) = (f.clone(), c.clone());
        tokio::spawn(async move { f.kernel.handle(c, request("openai_realtime", 1)).await })
    };
    arrived(entered_rx).await;
    // Release the mint-thread barrier while the actual route mutex remains held.
    if route_held {
        start.send(()).unwrap();
    }
    invalidate(&f, cut, c.deadline).await;
    let initial = usize::from(route_held);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        initial,
        "{cut:?}: no queued secret read"
    );
    assert_eq!(
        p.seen.lock().unwrap().len(),
        initial,
        "{cut:?}: no queued provider traffic"
    );
    // Keep the mint-thread barrier held through both assertions: a live
    // invocation may read its secret as soon as the worker is released.
    if !route_held {
        start.send(()).unwrap();
    }
    if let Some(t) = blocker {
        provider_release.send(()).unwrap();
        t.await.unwrap().unwrap();
    }
    // Only a live invocation can reach the second (or first) provider request.
    if matches!(cut, Cut::Live) {
        provider_release.send(()).unwrap();
    }
    let reply = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    if matches!(cut, Cut::Live) {
        assert_eq!(reply["type"], "reply", "{reply}");
        assert_eq!(
            reply["result"]["expires_at"], 102,
            "fresh time after route wait"
        );
        assert_eq!(reads.load(Ordering::SeqCst), initial + 1);
        assert_eq!(p.seen.lock().unwrap().len(), initial + 1);
    } else {
        assert_eq!(code(&reply), "permission_denied", "{cut:?}: {reply}");
        assert_eq!(
            reads.load(Ordering::SeqCst),
            initial,
            "{cut:?}: secret read after invalidation"
        );
        assert_eq!(
            p.seen.lock().unwrap().len(),
            initial,
            "{cut:?}: provider after invalidation"
        );
        assert!(!reply.to_string().contains("ek_ephemeral_canary_91"));
    }
    assert!(!f.durable().contains(KEY));
    assert!(!f.durable().contains("ek_ephemeral_canary_91"));
}

#[tokio::test]
async fn original_authority_rechecked_after_mint_thread_wait() {
    for cut in [
        Cut::Revoke,
        Cut::Replace,
        Cut::GrantExpiry,
        Cut::Deadline,
        Cut::Live,
    ] {
        waiting(cut, false).await;
    }
}
#[tokio::test]
async fn original_authority_rechecked_after_actual_route_mutex_wait() {
    for cut in [
        Cut::Revoke,
        Cut::Replace,
        Cut::GrantExpiry,
        Cut::Deadline,
        Cut::Live,
    ] {
        waiting(cut, true).await;
    }
}

#[tokio::test]
async fn actual_secret_read_holds_revocation_custody_but_actual_provider_does_not() {
    let (provider_tx, provider_rx) = mpsc::channel();
    let (provider_release, provider_go) = mpsc::channel();
    let p = provider(200, token_reply(), Some((provider_tx, provider_go)));
    let (secret_tx, secret_rx) = mpsc::channel();
    let (secret_release, secret_go) = mpsc::channel();
    let reads = Arc::new(AtomicUsize::new(0));
    let m = production(
        &p.endpoint,
        Secrets {
            reads: reads.clone(),
            hold: Some((secret_tx, secret_go)),
        },
    );
    let f = Arc::new(fixture(Some(m), vec![grant(1, 1000)]).await);
    let task = {
        let f = f.clone();
        tokio::spawn(async move { f.handle(request("openai_realtime", 1)).await })
    };
    arrived(secret_rx).await;
    let mut revoke = {
        let f = f.clone();
        tokio::spawn(async move { f.kernel.revoke_peer(f.device).await })
    };
    // Poll the actual revocation to Pending while SecretStore::get is held.
    let pending = match tokio::time::timeout(Duration::from_millis(100), &mut revoke).await {
        Err(_) => true,
        Ok(result) => {
            result.unwrap().unwrap();
            false
        }
    };
    secret_release.send(()).unwrap();
    if !pending {
        let _ = provider_release.send(());
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        panic!("revocation committed inside actual SecretStore::get");
    }
    arrived(provider_rx).await;
    let revoked = tokio::time::timeout(Duration::from_secs(1), &mut revoke).await;
    // Always retire the held real HTTP call, even when a boundary mutant fails.
    provider_release.send(()).unwrap();
    assert!(
        pending,
        "revocation committed inside actual SecretStore::get"
    );
    revoked
        .expect("provider network wait must not hold Kernel custody")
        .unwrap()
        .unwrap();
    let reply = task.await.unwrap();
    assert_eq!(code(&reply), "permission_denied", "{reply}");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(p.seen.lock().unwrap().len(), 1);
    assert!(!reply.to_string().contains("ek_ephemeral_canary_91"));
    assert!(!f.durable().contains(KEY));
    assert!(!f.durable().contains("ek_ephemeral_canary_91"));
}

#[tokio::test]
async fn secret_completion_resamples_policy_time_and_rejects_expired_grant_or_deadline() {
    for cut in [Cut::Live, Cut::GrantExpiry, Cut::Deadline] {
        let p = provider(200, token_reply(), None);
        let reads = Arc::new(AtomicUsize::new(0));

        let (tx, rx) = mpsc::channel();
        let (release, go) = mpsc::channel();
        let m = production(
            &p.endpoint,
            Secrets {
                reads: reads.clone(),
                hold: Some((tx, go)),
            },
        );
        let f = fixture(Some(m), vec![grant(1, 1000)]).await;
        // Advance the trusted Kernel clock while the actual get is held;
        // the returned policy sample must come from after secret completion.
        let c = RequestContext {
            invocation: Default::default(),
            peer: f.device,
            local: f.hub,
            deadline: tokio::time::Instant::now() + Duration::from_millis(500),
        };
        let k = f.kernel.clone();
        let ctx = c.clone();
        let task = tokio::spawn(async move { k.handle(ctx, request("openai_realtime", 1)).await });
        arrived(rx).await;
        invalidate(&f, cut, c.deadline).await;
        release.send(()).unwrap();
        let reply = task.await.unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        if matches!(cut, Cut::Live) {
            assert_eq!(
                reply["result"]["expires_at"], 102,
                "time must be sampled after secret completion"
            );
            assert_eq!(p.seen.lock().unwrap().len(), 1);
        } else {
            assert_eq!(code(&reply), "permission_denied", "{reply}");
            assert!(p.seen.lock().unwrap().is_empty());
        }
    }
}
