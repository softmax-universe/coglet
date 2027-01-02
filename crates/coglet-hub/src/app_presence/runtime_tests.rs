use super::*;
#[cfg(test)]
mod browser_wait_tests {
    use super::*;
    #[test]
    fn a_wait_always_leaves_time_to_answer() {
        let seconds =
            |asks, left| browser_wait(asks, Duration::from_secs(left)).map(|wait| wait.as_secs());
        assert_eq!(seconds(true, 300), Some(240));
        assert_eq!(seconds(true, 160), Some(110));
        assert_eq!(seconds(true, 80), Some(30));
        assert_eq!(seconds(true, 79), None, "too short to read a card");
        assert_eq!(seconds(false, 300), Some(75));
        assert_eq!(seconds(false, 60), Some(10));
        assert_eq!(seconds(false, 50), None);
        assert_eq!(seconds(false, 0), None);
    }
    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_after_an_unanswered_call() {
        let mut app = AppCalls::default();
        let wait = Some(Duration::from_secs(110));
        let answered = app.browser(wait, || async { Ok(json!("answer")) }).await;
        assert_eq!(answered.unwrap(), json!("answer"));
        assert!(!app.unanswered);
        let gone = app.browser(wait, || async { Err("gone".to_owned()) }).await;
        assert!(gone.is_err(), "a lost app still ends the turn");
        let start = tokio::time::Instant::now();
        let card = app.browser(wait, std::future::pending).await.unwrap();
        assert_eq!(card["result"]["error"], "deadline_exceeded");
        assert_eq!(start.elapsed(), Duration::from_secs(110));
        let mut sent = false;
        let next = app
            .browser(wait, || {
                sent = true;
                async { Ok(json!("late")) }
            })
            .await;
        assert_eq!(next.unwrap(), not_sent());
        assert!(!sent);
    }
    #[tokio::test]
    async fn a_call_without_enough_time_is_not_sent() {
        let mut app = AppCalls::default();
        let result = app
            .browser(None, || async { panic!("must not be sent") })
            .await;
        assert_eq!(result.unwrap(), not_sent());
        assert!(!app.unanswered, "later calls may still fit");
    }
}
#[cfg(test)]
mod cleaner_cancellation_tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn abort_during_secret_refresh_never_sends_transcript() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let (entered, entering) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = Mutex::new(released);
        let pool = Arc::new(crate::app_presence::cleaner::CleanerPool::new(
            format!(
                "http://{}/v1/chat/completions",
                listener.local_addr().unwrap()
            ),
            "gpt-5.4-mini".into(),
            Arc::new(move |_| {
                entered.send(()).unwrap();
                released.lock().unwrap().recv().unwrap();
                Ok("test-only-key".into())
            }),
        ));
        let (done, completion) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let stopped = Arc::new(AtomicBool::new(false));
            let _guard = CancelOnDrop::new(stopped.clone());
            tokio::task::spawn_blocking(move || {
                let result = pool.clean_blocking("private transcript", &Default::default(), || {
                    !stopped.load(Ordering::Acquire)
                });
                let _ = done.send(result);
            })
            .await
            .unwrap();
        });
        tokio::task::spawn_blocking(move || {
            entering
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
        })
        .await
        .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), completion)
                .await
                .unwrap()
                .unwrap(),
            None
        );
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }
}
