//! Aggregates deliberately invoke shared production-path traces, not other
//! test functions. Existing focused selectors remain for diagnosis. Each trace
//! creates its own durable stores and unique endpoint pair; no mocked replies,
//! retained test result, skipped phase or manufactured runtime ACK is accepted.
use super::*;

#[cfg(unix)]
#[test]
fn private_owner_transfer_reconnect_restart() {
    // Actual authenticated old sessions + delayed publications before reconnect,
    // followed by independently killed/reopened processes at ALL seven durable
    // saga phases. The children run the original exact crash selector, and the
    // aggregate waits for each fresh-process authenticated new-owner control.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        joined_seeded("manage.read", 1600, 151).await;
        joined_seeded("manage.tail_log", 1601, 152).await;
    });
    drop(rt);
    crash::run_all_phases();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_manage_owner_only() {
    // Real receiver-produced read/status/tail results stall before publication;
    // actual DeviceHandler preparation MUST await drain and reset before bytes.
    joined_seeded("manage.read", 1610, 171).await;
    joined_seeded("hub.status", 1611, 172).await;
    joined_seeded("manage.tail_log", 1612, 173).await;
    // Real receiver terminal error is held BEFORE Session can publish it.
    // Both participants must drain it before the router can activate B2.
    joined_terminal("manage.tail_log", 1613, 82, true).await;
    // Real WAMR detached step generates the original queued and applied receipt.
    // This poisons the mock guest and validates actual code hash and compute;
    // foreign method grants cannot replay step/receipt/status/log contents.
    native::owner_trace(191).await;
    // Range/existence errors, wrong-ticket/target/correlation, revoked local
    // actors and reverse-transfer old-history attempts use the same receiver.
    read_acceptance::read_trace(201).await;
}
