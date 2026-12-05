//! Real SQLite writer composition of the transport Gate, not hub/private policy.
use coglet_llm::pool_http::{Control, Error, Gate, Phase, Request, Result, exchange};
use rusqlite::Connection;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const BOUND: Duration = Duration::from_secs(5);
static BUSY: AtomicBool = AtomicBool::new(false);
struct Db {
    path: std::path::PathBuf,
}
impl Db {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pool-sqlite-{}-{}",
            std::process::id(),
            hex::encode(irohless_nonce())
        ));
        let db = Self { path };
        let conn = db.open();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE permission(allowed INTEGER); INSERT INTO permission VALUES(1); CREATE TABLE retained(body BLOB NOT NULL); CREATE TABLE audit(kind TEXT NOT NULL);").unwrap();
        db
    }
    fn open(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
}
fn irohless_nonce() -> [u8; 16] {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut b = [0; 16];
    b[..8].copy_from_slice(&NEXT.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    b[8..].copy_from_slice(
        &std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_le_bytes()[..8],
    );
    b
}
impl Drop for Db {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}
struct SqlGate {
    db: Connection,
}
impl Gate for SqlGate {
    type Writer = Connection;
    fn with_writer<T>(
        &mut self,
        _: Phase,
        control: &Control<'_>,
        callback: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<T> {
        loop {
            control.check()?;
            match self.db.execute_batch("BEGIN IMMEDIATE") {
                Ok(()) => break,
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.code == rusqlite::ErrorCode::DatabaseBusy =>
                {
                    thread::yield_now()
                }
                Err(_) => return Err(Error::Denied),
            }
        }
        let result = (|| {
            let allowed: bool = self
                .db
                .query_row("SELECT allowed FROM permission", [], |r| r.get(0))
                .map_err(|_| Error::Denied)?;
            if !allowed {
                return Err(Error::Denied);
            }
            control.check()?;
            let value = callback(&mut self.db)?;
            control.check()?;
            self.db.execute_batch("COMMIT").map_err(|_| Error::Denied)?;
            Ok(value)
        })();
        if result.is_err() {
            self.db.execute_batch("ROLLBACK").unwrap();
        }
        result
    }
}
fn request(address: std::net::SocketAddr) -> Request {
    Request::post(
        address,
        "/complete",
        &[("Content-Type", "application/json")],
        b"{}",
    )
    .unwrap()
}
fn retain(db: &mut Connection, response: coglet_llm::pool_http::Response<'_>) -> Result<()> {
    assert_eq!(response.status, 200);
    db.execute("INSERT INTO retained VALUES(?1)", [response.body])
        .map_err(|_| Error::Denied)?;
    db.execute("INSERT INTO audit VALUES('retained')", [])
        .map_err(|_| Error::Denied)?;
    Ok(())
}
fn server() -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        stream.set_write_timeout(Some(BOUND)).unwrap();
        let mut raw = Vec::new();
        loop {
            let mut b = [0; 1024];
            let n = stream.read(&mut b).unwrap();
            assert_ne!(n, 0);
            raw.extend_from_slice(&b[..n]);
            if raw.ends_with(b"\r\n\r\n{}") {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nretained")
            .unwrap();
    });
    (addr, handle)
}
#[test]
fn sqlite_same_writer_retention_reopens_and_audit_failure_rolls_back() {
    for fail in [false, true] {
        let fixture = Db::new();
        if fail {
            fixture.open().execute_batch("CREATE TRIGGER refuse_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
        }
        let mut gate = SqlGate { db: fixture.open() };
        let (addr, server) = server();
        let cancelled = AtomicBool::new(false);
        let result = exchange(
            request(addr),
            &mut gate,
            &Control {
                cancelled: &cancelled,
                deadline: Instant::now() + BOUND,
            },
            retain,
        );
        assert_eq!(result, if fail { Err(Error::Denied) } else { Ok(()) });
        server.join().unwrap();
        drop(gate);
        let reopened = fixture.open();
        let count: i64 = reopened
            .query_row("SELECT count(*) FROM retained", [], |r| r.get(0))
            .unwrap();
        let audit: i64 = reopened
            .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!((count, audit), if fail { (0, 0) } else { (1, 1) });
        if !fail {
            assert_eq!(
                reopened
                    .query_row("SELECT body FROM retained", [], |r| r.get::<_, Vec<u8>>(0))
                    .unwrap(),
                b"retained"
            );
        }
    }
}
#[test]
fn sqlite_observed_writer_contention_then_revoke_prevents_actual_connect() {
    let fixture = Db::new();
    let independent = fixture.open();
    independent.execute_batch("BEGIN IMMEDIATE").unwrap();
    let db = fixture.open();
    BUSY.store(false, Ordering::Release);
    db.busy_handler(Some(|_| {
        BUSY.store(true, Ordering::Release);
        false
    }))
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation = cancelled.clone();
    let client = thread::spawn(move || {
        exchange(
            request(addr),
            &mut SqlGate { db },
            &Control {
                cancelled: &cancellation,
                deadline: Instant::now() + BOUND,
            },
            |_, _| panic!("must not reach retention"),
        )
    });
    let deadline = Instant::now() + BOUND;
    while !BUSY.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "actual SQLite busy callback not observed"
        );
        thread::yield_now();
    }
    independent
        .execute_batch("UPDATE permission SET allowed=0; COMMIT")
        .unwrap();
    assert_eq!(client.join().unwrap(), Err(Error::Denied));
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    assert_eq!(
        fixture
            .open()
            .query_row("SELECT count(*) FROM retained", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
