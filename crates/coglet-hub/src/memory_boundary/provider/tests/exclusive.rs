//! Mutable remaining-owner identity controls. Still SYNTHETIC child authority.
use super::*;

struct MovingOwner {
    epoch: u64,
    phase: Phase,
    at: usize,
    seen: usize,
}
// SAFETY: Deliberately invalid synthetic test owner, never installed authority.
unsafe impl RemainingAuthority for MovingOwner {
    fn check(&mut self, _: &Transaction<'_>, phase: Phase) -> Result<()> {
        if phase == self.phase {
            self.seen += 1;
            if self.seen == self.at {
                self.epoch += 1;
            }
        }
        Ok(())
    }
    fn pins(&self) -> Result<serde_json::Value> {
        Ok(json!({"synthetic-original-epoch":self.epoch}))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_mutable_owner_cannot_switch_original_during_claim() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut owner = MovingOwner {
        epoch: 0,
        phase: Phase::Connect,
        at: 1,
        seen: 0,
    };
    let mut secret =
        |_: &str| -> coglet_llm::Result<String> { panic!("changed owner before claim") };
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut secret,
            &control(&stop),
            &mut owner,
            &|| Some(12)
        ),
        Err(RunError::NotClaimed)
    ));
    assert_eq!(owner.seen, 1);
    assert_eq!(
        f.store
            .db
            .query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_mutable_owner_switch_at_write_or_final_retention_never_escapes() {
    for (phase, at, request_crossed) in [(Phase::Write, 1, false), (Phase::Retain, 2, true)] {
        let mut f = Fixture::new().await;
        let call = f.call();
        let stop = AtomicBool::new(false);
        let mut owner = MovingOwner {
            epoch: 0,
            phase,
            at,
            seen: 0,
        };
        let (port, task) = server(|| {}, body());
        let mut secret = |_: &str| Ok("credential-unique-canary-7df4".into());
        assert!(
            matches!(
                run(
                    &f.capacity,
                    &mut f.store,
                    &f.pin,
                    &f.w,
                    &f.intent,
                    &call,
                    config(port),
                    &mut secret,
                    &control(&stop),
                    &mut owner,
                    &|| Some(12)
                ),
                Err(RunError::Uncertain)
            ),
            "{phase:?}"
        );
        assert_eq!(
            !task.join().unwrap().is_empty(),
            request_crossed,
            "{phase:?}"
        );
        assert_eq!(
            owner.seen, at,
            "exact mutable identity-change cut was reached"
        );
        assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
        let reply: Option<Vec<u8>> = f
            .store
            .db
            .query_row("SELECT reply FROM requests", [], |r| r.get(0))
            .unwrap();
        assert!(reply.is_none(), "late changed-owner settlement rolled back");
        let mut forbidden =
            |_: &str| -> coglet_llm::Result<String> { panic!("no resend after changed owner") };
        owner.epoch = 0; // Original binding restoration cannot authorize another send.
        assert_eq!(
            run(
                &f.capacity,
                &mut f.store,
                &f.pin,
                &f.w,
                &f.intent,
                &call,
                config(port),
                &mut forbidden,
                &control(&stop),
                &mut owner,
                &|| Some(13)
            )
            .unwrap(),
            Outcome::Existing
        );
        assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sole_store_provider_mutable_owner_switch_between_pending_wakes_refuses_callback() {
    let mut f = Fixture::new().await;
    let call = f.call();
    let stop = AtomicBool::new(false);
    let mut authority = MovingOwner {
        epoch: 0,
        phase: Phase::Retain,
        at: usize::MAX,
        seen: 0,
    };
    let mut secret = |_: &str| Err("no secret".into());
    assert!(matches!(
        run(
            &f.capacity,
            &mut f.store,
            &f.pin,
            &f.w,
            &f.intent,
            &call,
            config(1),
            &mut secret,
            &control(&stop),
            &mut authority,
            &|| Some(12)
        ),
        Err(RunError::Uncertain)
    ));
    let pins = binding(&config(1), &authority).unwrap();
    let clock = || Some(13);
    let mut owner = Owner {
        store: &mut f.store,
        session: &f.pin,
        witness: &f.w,
        intent: &f.intent,
        call: &call,
        binding: &pins,
        authority: &mut authority,
        clock: &clock,
    };
    assert!(
        owner
            .with_writer(Phase::Read, &control(&stop), |_| Ok(
                std::task::Poll::<()>::Pending
            ))
            .unwrap()
            .is_pending()
    );
    owner.authority.epoch += 1;
    assert!(
        owner
            .with_writer(
                Phase::Read,
                &control(&stop),
                |_| -> coglet_llm::pool_http::Result<()> {
                    panic!("changed owner must refuse before the next actual callback")
                }
            )
            .is_err()
    );
    assert_eq!(f.exposure(), ("uncertain".into(), 0, 2000));
}
