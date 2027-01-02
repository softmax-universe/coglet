    #[test]
    fn an_app_is_asked_through_the_cogent_and_only_its_number_counts() {
        let dir = tempfile::tempdir().unwrap();
        let stale = json!({"kind": "cogent.answer", "body": {"say": "old", "number": 0}});
        let said = format!(
            "data: {stale}\n\ndata: {{\"kind\":\"cogent.answer\",\"body\":{{\"say\":\"A list.\",\"number\":NUMBER}}}}\n\n"
        );
        let (url, told) = cogora(vec![
            whose(),
            (302, String::new()),
            whose(),
            (200, said),
            (403, String::new()),
        ]);
        let cogent = Cogent::new(Settings {
            stream_turn_logs: false,
            cloudflared: Some(tool(&dir, "echo aa.bb.cc")),
            token_socket: None,
            url,
        });
        let app = "/user/dana/runtimes/w1";
        let ask = || {
            cogent.ask_app(
                app,
                Some("What is open?"),
                false,
                Duration::from_secs(5),
                || true,
            )
        };
        assert_eq!(ask().unwrap()["say"], "A list.");
        assert_eq!(ask(), Err("denied"));
        for _ in 0..3 {
            told.recv().unwrap();
        }
        let (head, body) = told.recv().unwrap();
        assert!(head.starts_with("post /v1/coglets/user/dana/cogent-web:ask "));
        assert_eq!(body["body"]["app_ask"]["path"], app);
        assert_eq!(body["body"]["app_ask"]["text"], "What is open?");
    }

    #[test]
    fn stopped_app_questions_never_send_after_held_setup() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        for during_token in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let entered = dir.path().join("entered");
            let release = dir.path().join("release");
            let script = format!(
                "touch '{}'\nwhile test ! -f '{}'; do sleep 0.01; done\necho aa.bb.cc\n",
                entered.display(),
                release.display()
            );
            let executable = dir.path().join("token");
            std::fs::write(&executable, format!("#!/bin/sh\n{script}")).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let (url, told) = cogora(vec![whose()]);
            let cogent = Arc::new(Cogent::new(Settings {
                cloudflared: Some(executable),
                token_socket: None,
                url,
                stream_turn_logs: false,
            }));
            let stopped = Arc::new(AtomicBool::new(false));
            let mut lock = cogent.state.lock().unwrap();
            if !during_token {
                cogent.client(&mut lock).unwrap();
                lock.token = Some(AuthHeader {
                    name: "cf-access-token",
                    value: "aa.bb.cc".into(),
                });
                lock.path = Some(("/user/dana/cogent".into(), Instant::now()));
            }
            let (started, waiting) = mpsc::channel();
            let (c, stop) = (cogent.clone(), stopped.clone());
            let worker = std::thread::spawn(move || {
                c.ask_app(
                    "/user/dana/runtimes/w1",
                    Some("hello"),
                    false,
                    Duration::from_secs(1),
                    || {
                        let _ = started.send(());
                        !stop.load(Ordering::SeqCst)
                    },
                )
            });
            waiting.recv_timeout(Duration::from_secs(2)).unwrap();
            if during_token {
                drop(lock);
                let until = Instant::now() + Duration::from_secs(2);
                while !entered.exists() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(entered.exists());
                stopped.store(true, Ordering::SeqCst);
                std::fs::write(release, "").unwrap();
            } else {
                stopped.store(true, Ordering::SeqCst);
                drop(lock);
            }
            assert_eq!(worker.join().unwrap(), Err("stopped"));
            assert!(told.try_iter().all(|(head, _)| !head.starts_with("post ")));
        }
    }

