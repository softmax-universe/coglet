//! Actual common publisher + real iroh, with durable local two-connection drain.
//! Synthetic policy callback: NOT installed consumer/provider/private qualification.
use super::*;
use crate::{transport, wire};
use std::sync::atomic::AtomicUsize;

struct Observed {
    publication: Arc<DurablePublication>,
    polls: Arc<AtomicUsize>,
    pending: Arc<AtomicUsize>,
}
impl ReplyPublication for Observed {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        self.publication.with_poll(&mut || {
            self.polls.fetch_add(1, Ordering::SeqCst);
            poll()
        })
    }
    fn pending(&self) {
        self.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.publication.cancelled()
    }
}
async fn endpoint(window: Option<u32>) -> iroh::Endpoint {
    let config = iroh::endpoint::QuicTransportConfig::builder();
    let config = if let Some(window) = window {
        config
            .send_window(u64::from(window))
            .stream_receive_window(window.into())
            .build()
    } else {
        config.build()
    };
    iroh::Endpoint::builder(iroh::endpoint::presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .alpns(vec![transport::ALPN.to_vec()])
        .transport_config(config)
        .bind()
        .await
        .unwrap()
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("bounded actual publication observation");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn durable_drain_retires_actual_pending_stream_before_mutation_success() {
    for blocked in [false, true] {
        let f = Fixture::new();
        let a = endpoint(blocked.then_some(16)).await;
        let b = endpoint(blocked.then_some(16)).await;
        let accepted = {
            let b = b.clone();
            tokio::spawn(async move { b.accept().await.unwrap().await.unwrap() })
        };
        let address = iroh::EndpointAddr::new(b.id()).with_ip_addr(b.bound_sockets()[0]);
        let client = a.connect(address, transport::ALPN).await.unwrap();
        let server = accepted.await.unwrap();
        let (mut request, mut recv) = client.open_bi().await.unwrap();
        request.write_all(&[0]).await.unwrap();
        request.finish().unwrap();
        let (send, mut receive) = server.accept_bi().await.unwrap();
        assert_eq!(receive.read_to_end(1).await.unwrap(), vec![0]);
        let polls = Arc::new(AtomicUsize::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let registration = f.register();
        let observer: Arc<dyn ReplyPublication> = Arc::new(Observed {
            publication: registration,
            polls: polls.clone(),
            pending: pending.clone(),
        });
        let expected = crate::peering::peer_accepted(&"a1".repeat(16));
        let reply = expected.clone();
        let writer =
            tokio::spawn(async move { transport::publish_reply(send, &reply, observer).await });
        let drain = f.drain();
        if blocked {
            until(|| pending.load(Ordering::SeqCst) > 0).await;
            let prior = polls.load(Ordering::SeqCst);
            assert_eq!(f.other.revoke_peer(f.peer), Err(AuthorityError::Storage));
            f.other.begin_publication_drain(&drain).unwrap();
            assert!(!f.other.publication_drain_ready(&drain).unwrap());
            assert_eq!(f.finish(&drain), Err(AuthorityError::ResourceExhausted));
            // Do not return any receive credit: timer-only cancellation must reset
            // the actual owner, with no post-deny syscall or fabricated ACK.
            assert!(
                tokio::time::timeout(Duration::from_secs(5), writer)
                    .await
                    .unwrap()
                    .unwrap()
                    .is_err()
            );
            assert_eq!(polls.load(Ordering::SeqCst), prior);
            match tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(4096))
                .await
                .unwrap()
            {
                Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(
                    code,
                ))) => assert_eq!(code, 1u32.into()),
                other => {
                    panic!("durable drain must reset(1), not disclose terminal frame: {other:?}")
                }
            }
        } else {
            let actual = tokio::time::timeout(Duration::from_secs(5), wire::read_frame(&mut recv))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(actual, expected);
            assert!(recv.read_to_end(1).await.unwrap().is_empty());
            tokio::time::timeout(Duration::from_secs(5), writer)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            f.other.begin_publication_drain(&drain).unwrap();
        }
        until(|| f.other.publication_drain_ready(&drain).unwrap()).await;
        // Original authority mutation and original drain complete in one writer.
        {
            let mut state = f.other.0.lock().unwrap();
            let tx = state
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            Authority::revoke_peer_in(&tx, f.peer).unwrap();
            Authority::complete_publication_drain_in(&tx, &drain).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(
            f.authority
                .authorize(f.peer, "hub.health", None, Some(1), 1),
            Err(AuthorityError::PermissionDenied)
        );
        client.close(0u32.into(), b"done");
        server.close(0u32.into(), b"done");
        a.close().await;
        b.close().await;
    }
}

#[test]
fn process_registration_helper() {
    let Some(root) = std::env::var_os("COGLET_PUBLICATION_TEST_CHILD") else {
        return;
    };
    let authority = Authority::open(std::path::PathBuf::from(root).join("authority.db")).unwrap();
    let _registration = authority
        .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
        .unwrap();
    use std::io::{Read, Write};
    println!("registered");
    std::io::stdout().flush().unwrap();
    let mut byte = [0u8];
    let _ = std::io::stdin().read(&mut byte);
}
#[test]
fn killed_independent_owner_never_becomes_a_synthetic_drain_ack() {
    use std::io::BufRead;
    let f = Fixture::new();
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Child(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "authority::publication::tests::wire::process_registration_helper",
                "--nocapture",
            ])
            .env("COGLET_PUBLICATION_TEST_CHILD", &f.root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let line = line.unwrap();
            if line == "registered" {
                tx.send(()).unwrap();
                return;
            }
        }
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("real child committed registration");
    reader.join().unwrap();
    let drain = f.drain();
    f.other.begin_publication_drain(&drain).unwrap();
    assert!(!f.other.publication_drain_ready(&drain).unwrap());
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    let reopened = Authority::open(f.root.join("authority.db")).unwrap();
    assert!(!reopened.publication_drain_ready(&drain).unwrap());
    assert_eq!(reopened.revoke_peer(f.peer), Err(AuthorityError::Storage));
    assert_eq!(f.finish(&drain), Err(AuthorityError::ResourceExhausted));
    assert!(
        reopened
            .register_publication(&"aa".repeat(32), &"bb".repeat(32), |_| Ok(()))
            .is_err()
    );
    // No recovery/sweep rewrites the original child's registration or drain.
    let state = reopened.0.lock().unwrap();
    let custody: (String, String, i32) = state
        .db
        .query_row(
            "SELECT owner,custody,active FROM proto_publications",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(custody, ("aa".repeat(32), "bb".repeat(32), 1));
}
