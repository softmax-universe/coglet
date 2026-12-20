//! Trace-receipt commit/publication recovery, through the real `cogletd` process
//! (native WAMR, authenticated iroh, the immutable product guest and, for the
//! full-turn case, a real loopback TCP fake provider).
//!
//! The receipt is only a publication of an already committed debug step. A step
//! that commits while the archive path is unusable (a regular file occupies the
//! archive directory, which fails for any uid) leaves exactly the durable state a
//! crash between commit and publication leaves: applied `manage.step` operation,
//! committed record, no archive. Recovery must publish the same content-addressed
//! archive from that durable boundary, with no extra guest step or provider call.
use super::*;

impl Shadow {
    /// Occupy the archive path so publication fails; restores via `unblock`.
    fn block_archive(&self) {
        std::fs::write(&self.traces, b"not a directory").unwrap();
    }
    fn unblock_archive(&self) {
        std::fs::remove_file(&self.traces).unwrap();
    }

    /// `manage.step` under a caller-chosen correlation ID, for original-ID retries.
    async fn step_request(&mut self, id: &str) -> Value {
        let request = self.env.request_with(
            "manage.step",
            id.to_owned(),
            json!({}),
            &self.env.actor.clone(),
            Some(self.env.ticket.clone()),
        );
        self.env.call(request).await
    }

    /// The archive must be the complete, content-addressed, importable trace.
    fn ingest_receipt(&self, name: &str, file: &Path) -> Vec<u8> {
        let bytes = std::fs::read(file).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-key"));
        let mut traces = coglet_runtime::trace::Store::open(
            self.root.join(format!("{name}.sqlite")),
            trace_limits(),
        )
        .unwrap();
        let id = traces.ingest(name, 1_000, &bytes).unwrap();
        assert_eq!(
            file.file_name().unwrap().to_str().unwrap(),
            format!("{id}.trace.json")
        );
        assert_eq!(traces.fetch(&id).unwrap(), bytes);
        bytes
    }

    async fn wait_for_receipt(&self, limit: Duration) -> Vec<PathBuf> {
        let deadline = tokio::time::Instant::now() + limit;
        while receipts(&self.traces).is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        receipts(&self.traces)
    }

    async fn assert_no_step_after(&mut self, step: u64) {
        assert!(
            self.read(&format!("@step/{}", step + 1)).await.is_none(),
            "recovery executed another guest step"
        );
    }
}

/// A committed step whose archive write failed is republished by the ORIGINAL
/// `manage.step` retry: same stored receipt, same archive, no further step.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_receipt_write_failure_is_repaired_by_original_step_retry() {
    tokio::time::timeout(Duration::from_secs(420), async {
        let mut shadow = Shadow::start(0x63).await;
        shadow.block_archive();
        // A turn the guest refuses commits a settled step with no LLM request, so
        // the boundary is immediately quiescent (no provider is involved at all).
        let stranger = shadow.env.other_actor.clone();
        shadow
            .deliver(turn_message(
                &stranger,
                2,
                turn(DEVICE, DEVICE, UTTERANCE, "[probe] hello"),
            ))
            .await;
        let id = shadow.env.next();
        let first = shadow.step_request(&id).await;
        assert_eq!(first["result"]["receipt"]["state"], "applied", "{first}");
        let step = first["result"]["step"].as_u64().unwrap();
        assert_eq!(shadow.record(step).await["status"], "committed");
        assert!(
            receipts(&shadow.traces).is_empty(),
            "write must have failed"
        );
        assert!(
            shadow.child_log().contains("trace receipt"),
            "failure is visible: {}",
            shadow.child_log()
        );

        // The operator fixes the archive path and retries the SAME operation ID.
        shadow.unblock_archive();
        let retry = shadow.step_request(&id).await;
        assert_eq!(
            retry["result"], first["result"],
            "stored receipt is replayed"
        );
        let files = shadow.wait_for_receipt(Duration::from_secs(30)).await;
        assert_eq!(files.len(), 1, "{}", shadow.child_log());
        let bytes = shadow.ingest_receipt("write-failure", &files[0]);
        shadow.assert_no_step_after(step).await;

        // Further identical retries are no-ops: one immutable archive.
        let again = shadow.step_request(&id).await;
        assert_eq!(again["result"], first["result"]);
        assert_eq!(receipts(&shadow.traces), files);
        assert_eq!(std::fs::read(&files[0]).unwrap(), bytes);
        shadow.assert_no_step_after(step).await;
    })
    .await
    .expect("write-failure recovery exceeded its bounded deadline");
}

/// Full turn (real TCP provider call) commits, then the daemon dies before the
/// archive is published. Restart alone, with no request from anyone, publishes
/// the same archive without a second provider call or guest step; the original
/// retry and a second restart leave that single archive untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn committed_turn_receipt_is_published_on_restart_without_provider_or_step() {
    tokio::time::timeout(Duration::from_secs(480), async {
        let reply_json =
            r#"{"text":"The probe garden gate sticks; try oiling the hinge.","expression":"happy"}"#;
        let fake = Fake::start(reply_json);
        let mut shadow = Shadow::start(0x64).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let mut gateway = gateway(
            &shadow.root.join("gateway.db"),
            &coglet,
            provider.required_ceiling(),
        );
        shadow.block_archive();
        let router = shadow.router.clone();
        shadow
            .deliver(turn_message(
                &router,
                1,
                turn(DEVICE, DEVICE, UTTERANCE, "[probe] why does the garden gate stick"),
            ))
            .await;
        let first = shadow.step().await;
        let deliveries = shadow
            .drive_outbox(first, &mut gateway, &mut provider)
            .await;
        assert_eq!(deliveries.len(), 1);
        assert_eq!(fake.hits(), 1);
        let id = shadow.env.next();
        let committed = shadow.step_request(&id).await;
        assert_eq!(committed["result"]["receipt"]["state"], "applied", "{committed}");
        let step = committed["result"]["step"].as_u64().unwrap();
        assert!(step > first);
        let state = shadow.shadow_state().await;
        assert_eq!(state["plan"]["expression"], "happy");
        assert!(receipts(&shadow.traces).is_empty(), "publication failed");

        // Crash after commit, before publication; the fault is then cleared.
        drop(gateway);
        shadow.child.kill_and_wait();
        shadow.unblock_archive();
        shadow.restart().await; // kill_and_wait is idempotent on the dead child
        let files = shadow.wait_for_receipt(Duration::from_secs(60)).await;
        assert_eq!(files.len(), 1, "{}", std::fs::read_to_string(shadow.root.join("restart.log")).unwrap_or_default());
        let bytes = shadow.ingest_receipt("restart-repair", &files[0]);
        assert_eq!(shadow.shadow_state().await, state);
        shadow.assert_no_step_after(step).await;
        let mut gateway = self::gateway(
            &shadow.root.join("gateway.db"),
            &coglet,
            provider.required_ceiling(),
        );
        assert!(
            !gateway
                .dispatch_next(|_| panic!("recovery must not call the provider"))
                .unwrap()
        );
        assert_eq!(fake.hits(), 1, "exactly one provider call across the crash");

        // Original-ID retry returns the stored receipt and publishes nothing new.
        let retry = shadow.step_request(&id).await;
        assert_eq!(retry["result"], committed["result"]);
        assert_eq!(receipts(&shadow.traces), files);

        // A second restart re-derives the same archive from the same boundary.
        shadow.restart().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(receipts(&shadow.traces), files);
        assert_eq!(std::fs::read(&files[0]).unwrap(), bytes);
        shadow.assert_no_step_after(step).await;
        assert_eq!(fake.hits(), 1);
    })
    .await
    .expect("restart recovery exceeded its bounded deadline");
}
