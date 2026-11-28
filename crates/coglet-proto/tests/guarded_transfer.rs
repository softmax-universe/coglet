//! Authority timing of raw transfer only. The counted sink is intentionally
//! synthetic: these tests do not establish disk durability or grant policy.
use coglet_proto::transfer::{DurableSink, receive_chunks_guarded, send_chunks};
use sha2::{Digest, Sha256};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Counted(Arc<AtomicUsize>);
impl DurableSink for Counted {
    async fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.fetch_add(bytes.len(), Ordering::SeqCst);
        Ok(())
    }
}

async fn guarded(deny_at: usize) -> (bool, usize, usize) {
    let (mut client, mut server) = tokio::io::duplex(200000);
    let consumed = Arc::new(AtomicUsize::new(0));
    let observed = consumed.clone();
    let receiving = tokio::spawn(async move {
        let (mut recv, mut send) = tokio::io::split(&mut server);
        let calls = AtomicUsize::new(0);
        let result = receive_chunks_guarded(
            &mut send,
            &mut recv,
            &"ab".repeat(16),
            1,
            &hex::encode(Sha256::digest([9])),
            &mut Counted(consumed),
            &|| {
                let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call >= deny_at {
                    Err(io::Error::new(io::ErrorKind::PermissionDenied, "revoked"))
                } else {
                    Ok(())
                }
            },
        )
        .await;
        (result.is_ok(), calls.load(Ordering::SeqCst))
    });
    let sending = tokio::spawn(async move {
        let (mut recv, mut send) = tokio::io::split(&mut client);
        send_chunks(
            &mut send,
            &mut recv,
            &"ab".repeat(16),
            1,
            &mut [9].as_slice(),
        )
        .await
    });
    let (ok, calls) = tokio::time::timeout(std::time::Duration::from_secs(5), receiving)
        .await
        .unwrap()
        .unwrap();
    let _ = sending.await.unwrap();
    (ok, calls, observed.load(Ordering::SeqCst))
}

#[tokio::test]
async fn refusal_before_credit_never_consumes_bytes() {
    assert_eq!(guarded(1).await, (false, 1, 0));
}
#[tokio::test]
async fn revocation_at_chunk_blocks_sink_even_with_outstanding_credit() {
    assert_eq!(guarded(2).await, (false, 2, 0));
}
#[tokio::test]
async fn revocation_during_sink_io_blocks_further_credit_and_completion() {
    assert_eq!(guarded(3).await, (false, 3, 1));
}
#[tokio::test]
async fn end_frame_rechecks_authority_and_success_control() {
    assert_eq!(guarded(4).await, (false, 4, 1));
    assert_eq!(guarded(usize::MAX).await, (true, 4, 1));
}
