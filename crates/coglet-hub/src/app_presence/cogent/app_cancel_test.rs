use super::*;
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
                cloudflared: executable,
                url,
            }));
            let stopped = Arc::new(AtomicBool::new(false));
            let mut lock = cogent.state.lock().unwrap();
            if !during_token {
                cogent.client(&mut lock).unwrap();
                lock.token = Some("aa.bb.cc".into());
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

