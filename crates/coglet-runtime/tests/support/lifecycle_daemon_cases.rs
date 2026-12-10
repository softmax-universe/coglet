use super::*;

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cogletd_subprocess_enrolls_installs_starts_stops_and_replays_after_sigkill() {
    subprocess_lifecycle(false, false).await;
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn running_coglet_resumes_execution_after_daemon_restart() {
    subprocess_lifecycle(true, false).await;
}

#[cfg(feature = "native-engine")]
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_revalidation_refuses_tampered_artifact() {
    subprocess_lifecycle(true, true).await;
}

#[cfg(target_os = "linux")]
async fn subprocess_lifecycle(resume: bool, tamper: bool) {
    timed!(async {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut env = Env::new(0x33, Options::default()).await.unwrap();
        // A distinct device ensures the child's first enrollment consumes a real
        // invite; the in-process fixture device never provisions this hub peer.
        let device_key = key(0x33, 4);
        let device = device_key.public();
        let root = env.root.join("child");
        std::fs::create_dir(&root).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires = now.max(T0) + 100_000;
        let delegation = Env::delegation_for(
            &env.coglet_key,
            &env.coglet,
            env.hub.id().to_string(),
            device.to_string(),
            DELEGATION_GEN,
            expires,
            &Options::default().delegation_methods,
        );
        let authority_path = root.join("authority.sqlite");
        {
            let authority = Authority::open(&authority_path).unwrap();
            authority.open_window(Duration::from_secs(60)).unwrap();
            let grants: Vec<_> = METHODS
                .iter()
                .map(|method| Grant {
                    method: (*method).into(),
                    target: Some(env.coglet.clone()),
                    expires,
                    generation: GRANT_GEN,
                })
                .collect();
            let invite = authority
                .issue_invite(env.hub.id(), Duration::from_secs(60), grants.clone())
                .unwrap();
            authority.enroll(env.hub.id(), Some(&invite)).unwrap();
            let scope = Scope {
                actor: env.actor.clone(),
                ticket: Some(env.ticket.clone()),
            };
            for grant in &grants {
                authority
                    .provision_scope(env.hub.id(), &scope, grant)
                    .unwrap();
            }
            authority
                .accept_delegation(env.hub.id(), device, &env.coglet, &delegation, || Some(now))
                .unwrap();
        }
        let identity = root.join("identity");
        // Create privately, not write-then-chmod, so no transient public key file.
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&identity)
            .unwrap()
            .write_all(&device_key.to_bytes())
            .unwrap();
        assert_eq!(
            std::fs::metadata(&identity).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let invite = env
            .hub
            .invite(
                device,
                Duration::from_secs(60),
                vec![Grant {
                    method: "hub.health".into(),
                    target: None,
                    expires,
                    generation: 0,
                }],
            )
            .await
            .unwrap();
        let addr = *env.hub.addr().ip_addrs().next().unwrap();
        let config_path = root.join("router.json");
        let mut config = json!({"hub":env.hub.id().to_string(),"device":device.to_string(),
            "identity_path":identity,"authority_path":authority_path,"validator_path":validator_path(),
            "wal_root":root.join("wal"),"quarantine":root.join("quarantine"),
            "catalog":env.config.catalog,"grants":env.config.grants,"targets":{(env.coglet.clone()):{
                "grant_generation":GRANT_GEN,"delegation_generation":DELEGATION_GEN,
                "native_schedule":if NATIVE { json!({"trace_id":"11".repeat(16),"seed":1,"runtime_bytes":8_388_608,"stack_bytes":65_536}) } else { Value::Null }}},
            "kill_switch":env.root.join("kill.json"),"hub_addr":addr,"invite":invite});
        let surface = format!("surface:{}", key(0x33, 5).public());
        let socket = env._dir.path().join("adapter/control");
        if resume {
            let binding = root.join("binding.json");
            std::fs::write(
                &binding,
                serde_json::to_vec(&json!({"surface":surface,"permitted_coglets":[env.coglet]}))
                    .unwrap(),
            )
            .unwrap();
            config["adapter"] = json!({"socket":socket,"binding":binding,"uid":unsafe { libc::geteuid() },"coglet":env.coglet});
            config["catalog"] = restart_adapter::catalog();
            config["grants"] = json!({"coglet":env.coglet,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"]});
        }
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let log = root.join("child.log");
        let mut child = ChildGuard::spawn(&config_path, &log);
        env.session = child_session(&env.hub, device, &mut child, &log).await;
        assert_eq!(
            state(&env.simple("hub.status").await),
            ("stopped".into(), Value::Null)
        );
        let manifest = serde_json::to_vec(&json!({"version":"1.0","id":env.coglet,"subscriptions":["speech.start"],"required_capabilities":["speech.start"],"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":10000,"compute_mode":native_compute_mode(),"memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}})).unwrap();
        let extra = if resume {
            vec![("manifest.json", manifest.as_slice())]
        } else {
            vec![]
        };
        let bundle = env.bundle(1, None, &extra);
        assert_eq!(env.push(&bundle).await["result"]["state"], "applied");
        let receipt = env.install(&bundle.initial, &delegation).await;
        applied(&receipt);
        let start = env.simple("hub.start").await;
        if NATIVE {
            applied(&start);
            assert_eq!(
                state(&env.simple("hub.status").await),
                ("running".into(), json!(bundle.tip))
            );
        } else {
            assert_eq!(error_code(&start), "unavailable");
            assert_eq!(state(&env.simple("hub.status").await).0, "stopped");
        }
        let adapter = if resume {
            Some(restart_adapter::events(&socket, &surface, &env.coglet, 1, 1).await)
        } else {
            None
        };
        let before_step = if resume {
            restart_adapter::step_at_least(&mut env, 1).await
        } else {
            0
        };
        if !resume {
            applied(&env.simple("hub.stop").await);
        }
        let stopped = env.simple("hub.status").await["result"].clone();
        assert_eq!(stopped["state"], if resume { "running" } else { "stopped" });
        let wal = root
            .join("wal")
            .join(coglet_runtime::digest(env.coglet.as_bytes()))
            .join("state.wal");
        assert!(wal.is_file(), "child must create its own real WAL");
        let before = std::fs::read(&wal).unwrap();
        child.kill_and_wait();
        drop(adapter);
        if resume {
            // Supervisor owns this exact reaped child and its stale socket.
            std::fs::remove_file(&socket).unwrap();
        }
        if tamper {
            // Corrupt the ACTUAL retained signed artifact in the original WAL,
            // after reaping its owner. A fresh checksum models disk tampering;
            // the retired SQL ref ledger is no longer install authority.
            let mut store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let mut persisted = store.state().unwrap().clone();
            let signature = persisted
                .pointer_mut("/managed/identity/patch/signature")
                .expect("retained root patch signature");
            assert_ne!(*signature, json!("00".repeat(64)));
            *signature = json!("00".repeat(64));
            store.commit(&persisted, None).unwrap();
            let records = store.records().to_vec();
            drop(store);
            let tampered = std::fs::read(&wal).unwrap();
            config["invite"] = Value::Null;
            std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
            let log = root.join("tampered-restart.log");
            let mut refused = ChildGuard::spawn(&config_path, &log);
            let status = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Some(status) = refused.0.try_wait().unwrap() {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("tampered install must refuse before endpoint exposure");
            let stderr = std::fs::read_to_string(&log).unwrap();
            assert!(!status.success(), "{stderr}");
            assert!(
                // Retained signatures are now authenticated before publishing
                // the recovered service or checking its later policy binding.
                stderr.contains("cogletd router service: invalid installed identity"),
                "{stderr}"
            );
            assert!(
                !socket.exists(),
                "no adapter listener after failed recovery"
            );
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            assert_eq!(store.records(), records.as_slice(), "no new guest attempt");
            drop(store);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                tampered,
                "no repair or reinitialization"
            );
            return;
        }
        // Wait for the old authenticated transport to disappear before observing
        // a replacement session, rather than accidentally reusing the stale one.
        // QUIC cannot send a graceful close after SIGKILL; allow its bounded
        // idle timeout to retire the old connection (not just process exit).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(50);
        while tokio::time::Instant::now() < deadline {
            if env.hub.session(device).await.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(env.hub.session(device).await.is_none());
        config["invite"] = Value::Null; // recover already committed enrollment
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let mut restarted = ChildGuard::spawn(&config_path, &root.join("restart.log"));
        env.session =
            child_session(&env.hub, device, &mut restarted, &root.join("restart.log")).await;
        if resume {
            let status = env.simple("hub.status").await;
            assert_eq!(
                status["result"]["state"],
                if tamper { "faulted" } else { "running" },
                "{status}"
            );
            if tamper {
                assert_eq!(status["result"]["step"], before_step);
                assert_eq!(env.simple("hub.start").await["type"], "error");
            } else {
                let _adapter = restart_adapter::events(&socket, &surface, &env.coglet, 2, 3).await;
                assert!(
                    restart_adapter::step_at_least(&mut env, before_step + 1).await > before_step
                );
            }
        } else {
            assert_eq!(env.simple("hub.status").await["result"], stopped);
            assert_eq!(
                std::fs::read(&wal).unwrap(),
                before,
                "recovery must not replace/reinitialize WAL"
            );
        }
        // Exact same correlation and a new correlation both recover the original
        // install receipt from the original child's persisted state.
        if !tamper {
            let replay = env.request_with(
                "hub.install",
                receipt["correlation_id"].as_str().unwrap().into(),
                json!({"initial":bundle.initial,"delegation":delegation}),
                &env.actor,
                Some(env.ticket.clone()),
            );
            assert_eq!(env.call(replay).await, receipt);
            let replay = env.install(&bundle.initial, &delegation).await;
            assert_eq!(replay["result"], receipt["result"]);
        }
        applied(&env.simple("hub.stop").await);
        restarted.kill_and_wait();
        if resume {
            let store = coglet_runtime::DurableStore::open(&wal).unwrap();
            let after: Vec<_> = store
                .records()
                .iter()
                .filter(|record| {
                    record["step"]
                        .as_u64()
                        .is_some_and(|step| step > before_step)
                })
                .collect();
            if tamper {
                assert!(after.is_empty(), "refused recovery must not invoke a guest");
            } else {
                assert!(!after.is_empty());
                for record in after {
                    assert_eq!(record["status"], "committed", "{record}");
                    assert_eq!(record["engine"]["policy"], native_compute_mode());
                    assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
                    assert!(
                        record["events"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|event| event["kind"] == "speech.start"
                                && event["seq"].as_u64().is_some_and(|seq| seq >= 3))
                    );
                }
            }
        }
    });
}
