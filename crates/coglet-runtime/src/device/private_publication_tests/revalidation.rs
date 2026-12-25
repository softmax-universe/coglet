// ---------------------------------------------------------------------------
// Periodic durable revalidation while NO write poll occurs. Every change below
// is committed to the shared Authority database through an INDEPENDENT
// connection / Authority instance (or the trusted clock), never through this
// handler's local bind/unbind/prepare path, so only the revalidation in
// `ReplyPublication::cancelled` can observe it. This exercises periodic
// detection, not instantaneous external revocation or a real-time bound.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Hold {
    /// Reply blocked in `poll_write` (peer flow credit exhausted).
    Write,
    /// Whole reply + FIN accepted; transport awaits `SendStream::stopped()`.
    Fin,
}

#[derive(Clone, Copy, Debug)]
enum Change {
    GrantRevoked,
    DelegationRevoked,
    PeerRevoked,
    TicketEnded,
    Expired,
    ClockLost,
}

fn authority_path(f: &Fixture) -> std::path::PathBuf {
    f._root.path().join("authority.db")
}

fn apply(f: &Fixture, change: Change) {
    let independent = || Authority::open(authority_path(f)).unwrap();
    match change {
        Change::GrantRevoked => {
            let mut db = rusqlite::Connection::open(authority_path(f)).unwrap();
            coglet_common::sqlite::busy_timeout(&db, Duration::from_secs(5)).unwrap();
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            Authority::revoke_grant_in(&tx, f.hub.id(), "manage.read", Some(&f.coglet), 8).unwrap();
            tx.commit().unwrap();
        }
        Change::DelegationRevoked => independent()
            .revoke_delegation(f.hub.id(), &f.coglet)
            .unwrap(),
        Change::PeerRevoked => independent().revoke_peer(f.hub.id()).unwrap(),
        Change::TicketEnded => independent()
            .end_ticket(&Scope {
                actor: f.owner.clone(),
                ticket: Some(TICKET.into()),
            })
            .unwrap(),
        // Grant, scope and delegation all expire at 1000.
        Change::Expired => f.clock.store(1000, Ordering::SeqCst),
        Change::ClockLost => f.clock.store(CLOCK_LOST, Ordering::SeqCst),
    }
}

/// Send one read, never consume the reply, and wait until the transport is
/// provably in the requested state with its registration held.
async fn hold_reply(
    f: &Fixture,
    hold: Hold,
    id: u64,
    ticket: bool,
) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
    let mut request = read(&f.coglet, &f.path, &f.owner, id);
    if ticket {
        request["context"]["ticket"] = json!(TICKET);
    }
    hold_request(f, hold, request).await
}

async fn hold_request(
    f: &Fixture,
    hold: Hold,
    request: Value,
) -> (iroh::endpoint::SendStream, iroh::endpoint::RecvStream) {
    let (mut send, recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &request)
        .await
        .unwrap();
    send.finish().unwrap();
    match hold {
        Hold::Write => {
            tokio::time::timeout(Duration::from_secs(5), async {
                while f.gate.pending.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("must observe an actual Pending poll_write");
        }
        Hold::Fin => {
            tokio::time::timeout(Duration::from_secs(5), async {
                while f.gate.polled.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("reply never polled");
            // No later poll: the writer is past its last write, in `stopped()`.
            // A large reply may take several Ready polls; wait for quiescence.
            let mut polled = 0;
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    polled = f.gate.polled.load(Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if f.gate.polled.load(Ordering::SeqCst) == polled {
                        break;
                    }
                }
            })
            .await
            .expect("write polls never quiesced");
            assert!(polled >= 1);
            assert_eq!(f.gate.pending.load(Ordering::SeqCst), 0, "FIN state");
        }
    }
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    (send, recv)
}

async fn assert_code1_reset(recv: &mut iroh::endpoint::RecvStream) {
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(16384))
        .await
        .unwrap();
    assert!(
        matches!(result, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "expected actual code-1 reset, got {result:?}"
    );
}

fn cut_acks(hold: Hold) -> bool {
    matches!(hold, Hold::Fin)
}

/// Negative: change authority WITHOUT any local unbind/prepare while the reply
/// is blocked; the stream must be reset (code 1) and the registration released
/// within the detection window.
async fn revoked_independently(hold: Hold, change: Change) {
    let f = fixture_with(true, cut_acks(hold)).await;
    f.bind().await;
    let ticket = matches!(change, Change::TicketEnded);
    let (_send, mut recv) = hold_reply(&f, hold, 90, ticket).await;
    // Fresh checks pass while authority is intact: no spurious cancellation.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        f.handler.active_private_publications(&f.coglet),
        1,
        "{hold:?}/{change:?}: authorized stream cancelled without a change"
    );
    let polled = f.gate.polled.load(Ordering::SeqCst);
    let changed = std::time::Instant::now();
    apply(&f, change);
    tokio::time::timeout(Duration::from_secs(5), f.wait_idle())
        .await
        .unwrap_or_else(|_| panic!("{hold:?}/{change:?}: stream never cancelled"));
    assert!(
        changed.elapsed() < Duration::from_secs(3),
        "detection window exceeded: {:?}",
        changed.elapsed()
    );
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    // Registration release means the reset was QUEUED. A peer that reads before
    // the RESET_STREAM frame lands can still consume bytes it already holds
    // (unrecallable); give the loopback frame time to arrive before reading.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_code1_reset(&mut recv).await;
    assert_eq!(
        f.gate.polled.load(Ordering::SeqCst),
        polled,
        "periodic check, not a resumed write poll, must notice the change"
    );
    f.finish().await;
}

/// Positive control: with authority untouched, a blocked/unacknowledged reply
/// survives many revalidation intervals and is delivered intact once read.
async fn authorized_survives(hold: Hold) {
    let f = fixture_with(true, cut_acks(hold)).await;
    f.bind().await;
    let (_send, mut recv) = hold_reply(&f, hold, 91, false).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    let bytes = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(16384))
        .await
        .unwrap()
        .unwrap_or_else(|e| panic!("{hold:?}: authorized reply was reset: {e:?}"));
    assert!(bytes.len() >= 4, "complete frame length prefix");
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    assert_eq!(
        bytes.len(),
        size + 4,
        "one complete frame, no trailing bytes"
    );
    let reply = coglet_proto::wire::decode(&bytes[4..]).unwrap();
    assert_eq!(reply["type"], "reply");
    assert_eq!(reply["correlation_id"], format!("{:032x}", 91));
    let request = read(&f.coglet, &f.path, &f.owner, 92);
    let expected = f
        .handler
        .handle(
            RequestContext {
                peer: f.hub.id(),
                local: f.device.id(),
                deadline: tokio::time::Instant::now() + Duration::from_secs(10),
                invocation: Arc::new(()),
            },
            request,
        )
        .await;
    assert_eq!(expected["type"], "reply", "{expected}");
    assert_eq!(
        reply["result"], expected["result"],
        "complete expected result"
    );
    assert!(
        reply["result"]["text"]
            .as_str()
            .unwrap()
            .contains("speech.start")
    );
    // Restore the peer-to-device path: retransmission is acknowledged and the
    // registration is released only now, after delivery.
    f.gate.cut.store(false, Ordering::SeqCst);
    f.wait_idle().await;
    f.finish().await;
}

macro_rules! revalidation_cases {
    ($($name:ident: $hold:expr, $change:expr;)*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            revoked_independently($hold, $change).await;
        }
    )*};
}
revalidation_cases! {
    blocked_write_grant_revoked_by_independent_connection: Hold::Write, Change::GrantRevoked;
    blocked_write_delegation_revoked_by_independent_authority: Hold::Write, Change::DelegationRevoked;
    blocked_write_peer_revoked_by_independent_authority: Hold::Write, Change::PeerRevoked;
    blocked_write_ticket_ended_by_independent_authority: Hold::Write, Change::TicketEnded;
    blocked_write_grant_and_delegation_expiry: Hold::Write, Change::Expired;
    blocked_write_trusted_clock_loss: Hold::Write, Change::ClockLost;
    fin_await_grant_revoked_by_independent_connection: Hold::Fin, Change::GrantRevoked;
    fin_await_delegation_revoked_by_independent_authority: Hold::Fin, Change::DelegationRevoked;
    fin_await_peer_revoked_by_independent_authority: Hold::Fin, Change::PeerRevoked;
    fin_await_ticket_ended_by_independent_authority: Hold::Fin, Change::TicketEnded;
    fin_await_grant_and_delegation_expiry: Hold::Fin, Change::Expired;
    fin_await_trusted_clock_loss: Hold::Fin, Change::ClockLost;
}
