//! Synthetic native guest + actual current receiving-runtime Authority controls.
use super::*;
use coglet_llm::{
    broker_secrets::{BrokerSecret, TokenBrokerStore},
    http::SecretStore,
};

fn config(endpoint: &str) -> HttpConfig {
    HttpConfig {
        api: Api::OpenAi,
        endpoint: endpoint.into(),
        model: "fixture-pool".into(),
        secret_name: "host/pool".into(),
        max_output_tokens: 64,
        max_prompt_bytes: 4096,
        input_micro_per_token: 1,
        output_micro_per_token: 2,
        timeout: Duration::from_secs(5),
        chat: Default::default(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_pool_current_authority_fences_secret_wait_reply_and_restart() {
    for at_secret in [true, false] {
        let mut shadow = Shadow::start(if at_secret { 0xc1 } else { 0xc2 }).await;
        let authority = shadow.llm_authority();
        // Positive control uses exactly the same production checker as negatives.
        authority.authorize(&shadow.coglet).unwrap();
        assert!(authority.authorize("coglet:foreign").is_err());
        let original = shadow.config.clone();
        shadow.config["targets"][&shadow.coglet]["grant_generation"] = json!(GRANT_GEN + 1);
        assert!(shadow.llm_authority().authorize(&shadow.coglet).is_err());
        shadow.config = original.clone();
        shadow.config["targets"][&shadow.coglet]["delegation_generation"] =
            json!(DELEGATION_GEN + 1);
        assert!(shadow.llm_authority().authorize(&shadow.coglet).is_err());
        shadow.config = original;
        let original_ticket = shadow.env.ticket.clone();
        shadow.env.ticket = "ef".repeat(16);
        assert!(shadow.llm_authority().authorize(&shadow.coglet).is_err());
        shadow.env.ticket = original_ticket;
        authority.authorize(&shadow.coglet).unwrap();

        let scope = Scope {
            actor: shadow.router.clone(),
            ticket: Some(shadow.env.ticket.clone()),
        };
        let independent = Authority::open(shadow.root.join("authority.sqlite")).unwrap();
        let canary = format!("synthetic-authority-canary-{}", shadow.coglet);
        let hook = if at_secret {
            None
        } else {
            let (independent, scope) = (independent.clone(), scope.clone());
            Some(Box::new(move || independent.end_ticket(&scope).unwrap())
                as Box<dyn FnOnce() + Send>)
        };
        let pool = Pool::with_hook(Mode::Success, canary.clone(), hook);
        let exe = shadow.root.join("fixture-authority-broker");
        std::fs::write(&exe, "#!/bin/sh\nleft=$1; right=$2; shift 2\n[ \"$1 $2 $3\" = 'exec --scope user/coglet-pool-llm-token' ] || exit 8\nshift 6\nCOGLET_POOL_LLM_TOKEN=\"$left$right\" exec \"$@\"\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let split = canary.len() / 2;
        let mut aws = TokenBrokerStore::with_executable(
            BTreeMap::from([(
                "host/pool".into(),
                BrokerSecret::new("user/coglet-pool-llm-token", "COGLET_POOL_LLM_TOKEN"),
            )]),
            Duration::from_secs(2),
            exe.into_os_string(),
            vec![canary[..split].into(), canary[split..].into()],
        )
        .unwrap();
        let lookups = Arc::new(AtomicUsize::new(0));
        let calls = lookups.clone();
        // Signal only AFTER the actual AWS lookup has returned. The independent
        // SQL writer commits revocation before the SecretStore releases its wait.
        let (entered, waiting) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let revoker = if at_secret {
            Some(std::thread::spawn(move || {
                waiting.recv_timeout(Duration::from_secs(60)).unwrap();
                independent.end_ticket(&scope).unwrap();
                release.send(()).unwrap();
            }))
        } else {
            None
        };
        let store = move |name: &str| {
            let value = aws.get(name)?;
            calls.fetch_add(1, Ordering::SeqCst);
            if at_secret {
                entered.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(60)).unwrap();
            }
            Ok(value)
        };
        let mut provider = tokio::task::block_in_place(|| {
            let p = authority
                .pool(config(&pool.endpoint), store, "configured".into())
                .unwrap();
            Blocking {
                ceiling: p.required_ceiling(),
                inner: Some(Box::new(p)),
            }
        });
        let path = shadow.root.join("authority-gateway.db");
        let mut gateway = gateway(&path, &shadow.coglet, provider.required_ceiling());
        shadow
            .deliver(turn_message(
                &shadow.router,
                1,
                turn(
                    DEVICE,
                    DEVICE,
                    UTTERANCE,
                    "[probe] synthetic authority fence",
                ),
            ))
            .await;
        let step = shadow.step().await;
        let record = shadow.record(step).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        let coglet = shadow.coglet.clone();
        let router = shadow.router.clone();
        let trace = shadow.config["targets"][&coglet]["native_schedule"]["trace_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let target = StepTarget {
            coglet: &coglet,
            router: &router,
            target: DEVICE,
            trace: &trace,
            step,
            seq_floor: 1000,
        };
        let ids;
        {
            let mut link = authority.receiver(Link {
                shadow: &mut shadow,
                handle: tokio::runtime::Handle::current(),
                restart_before_confirmation: false,
            });
            ids = gateway.bind_step(&target, &record, &mut link).unwrap();
            let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
            assert!(
                report.confirmed.is_empty(),
                "revoked reply must never enter inbox"
            );
            if at_secret {
                assert_eq!(report.uncertain, ids);
            } else {
                assert_eq!(report.dispatched, ids);
                assert_eq!(report.denied, ids);
            }
        }
        if let Some(revoker) = revoker {
            revoker.join().unwrap();
        }
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert_eq!(pool.hits.load(Ordering::SeqCst), usize::from(!at_secret));
        let sql = rusqlite::Connection::open(&path).unwrap();
        let allocated: i64 = sql
            .query_row("SELECT COUNT(*) FROM driver_sequences", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            allocated, 0,
            "revocation cannot consume a delivery sequence"
        );
        assert!(authority.authorize(&coglet).is_err());
        // An entirely new checker/process must not turn the retained reply or
        // uncertain call into a fresh provider attempt. Never fabricate a receipt.
        drop(sql);
        drop(gateway);
        shadow.restart().await;
        let mut gateway = super::gateway(&path, &coglet, provider.required_ceiling());
        {
            let current = shadow.llm_authority();
            let mut link = current.receiver(Link {
                shadow: &mut shadow,
                handle: tokio::runtime::Handle::current(),
                restart_before_confirmation: false,
            });
            assert!(gateway.bind_step(&target, &record, &mut link).is_err());
            let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
            assert!(report.dispatched.is_empty());
            assert!(report.confirmed.is_empty());
        }
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert_eq!(pool.hits.load(Ordering::SeqCst), usize::from(!at_secret));
        let mut scanned = 0;
        scan(&shadow.root, &canary, &mut scanned);
        assert!(scanned > 5);
        shadow.child.kill_and_wait();
    }
}
