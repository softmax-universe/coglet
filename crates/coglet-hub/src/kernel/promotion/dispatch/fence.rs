//! Synchronous transport-poll component; never retain a writer across an async wait.
use crate::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::task::Poll;

pub(in crate::kernel::promotion) fn poll_transport<T, U>(
    db: &mut Connection,
    check: impl FnOnce(&Transaction<'_>) -> Result<Option<U>>,
    poll: impl FnOnce() -> Poll<T>,
    record: impl FnOnce(&Transaction<'_>, T) -> Result<U>,
) -> Result<Poll<U>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(cached) = check(&tx)? {
        return Ok(Poll::Ready(cached));
    }
    // Retain the cross-connection eligibility fence through this synchronous
    // poll and Ready recording only. Pending drops it before the caller waits.
    match poll() {
        Poll::Pending => Ok(Poll::Pending),
        Poll::Ready(reply) => {
            let reply = record(&tx, reply)?;
            tx.commit()?;
            Ok(Poll::Ready(reply))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;
    use std::future::{Future, poll_fn};
    use std::task::{Context, Waker};
    use std::time::Duration;

    // Component proof of the production poll boundary, not a wire/Kernel fixture.
    // The fake synchronous future attempts the exact cross-connection commit
    // that must not fit between the eligibility read and transport work.
    fn independent_writer(ready: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store.db");
        let mut db = Connection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE ended_tickets(ticket TEXT PRIMARY KEY);
             CREATE TABLE receipts(value TEXT);",
        )
        .unwrap();
        let other = Connection::open(&path).unwrap();
        crate::sqlite::busy_timeout(&other, Duration::ZERO).unwrap();
        let mut polls = 0;
        let mut sending = std::pin::pin!(poll_fn(|_| {
            polls += 1;
            let write = other.execute_batch(
                "BEGIN IMMEDIATE; INSERT INTO ended_tickets VALUES ('original'); COMMIT;",
            );
            assert!(
                matches!(write, Err(rusqlite::Error::SqliteFailure(ref e, _))
                    if e.code == rusqlite::ErrorCode::DatabaseBusy),
                "independent revocation committed between eligibility and transport poll: {write:?}",
            );
            if ready {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }));
        let mut cx = Context::from_waker(Waker::noop());
        let check = |tx: &Transaction<'_>| -> Result<Option<()>> {
            let ended: i64 =
                tx.query_row("SELECT count(*) FROM ended_tickets", [], |r| r.get(0))?;
            if ended != 0 {
                return Err(Error::Denied);
            }
            Ok(None)
        };
        let result = poll_transport(
            &mut db,
            check,
            || sending.as_mut().poll(&mut cx),
            |tx, ()| {
                // The Ready record also remains under the original writer fence.
                assert!(other.execute_batch("BEGIN IMMEDIATE").is_err());
                tx.execute("INSERT INTO receipts VALUES ('reply')", [])?;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(result.is_ready(), ready);
        assert_eq!(polls, 1);
        // Both Pending and Ready release the fence on return, before any wait.
        other
            .execute_batch(
                "BEGIN IMMEDIATE; INSERT INTO ended_tickets VALUES ('original'); COMMIT;",
            )
            .unwrap();
        let receipts: i64 = other
            .query_row("SELECT count(*) FROM receipts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(receipts, i64::from(ready));
        let result = poll_transport(
            &mut db,
            check,
            || -> Poll<()> { panic!("transport polled after committed revocation") },
            |_, ()| Ok(()),
        );
        assert!(matches!(result, Err(Error::Denied)));
    }

    #[test]
    fn transport_poll_fence_pending_blocks_independent_revocation() {
        independent_writer(false);
    }

    #[test]
    fn transport_poll_fence_ready_records_before_independent_revocation() {
        independent_writer(true);
    }
}
