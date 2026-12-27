//! A stall that the pending-reply revoke test can reach. In SQLite 3.51.1,
//! closing the last WAL connection took the file's lock mutex and then the
//! global unix mutex, while opening the same file took them in the other order.
use rusqlite::{Connection, ffi};
use std::{
    cell::Cell,
    ffi::{c_char, c_int, c_void},
    path::Path,
    sync::{
        OnceLock,
        mpsc::{Sender, channel},
    },
    time::Duration,
};

type Stat = unsafe extern "C" fn(*const c_char, *mut c_void) -> c_int;
static STAT: OnceLock<Stat> = OnceLock::new();
thread_local!(static PAUSE: Cell<Option<Sender<()>>> = const { Cell::new(None) });

// SQLite calls `stat` while an open holds the global mutex. Pause there once,
// long enough for the other thread's close to take the file's lock mutex.
unsafe extern "C" fn paused_stat(path: *const c_char, buf: *mut c_void) -> c_int {
    if let Some(paused) = PAUSE.take() {
        paused.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }
    // SAFETY: these are SQLite's own arguments for the call it replaced.
    unsafe { STAT.get().unwrap()(path, buf) }
}

/// Replace `stat` in SQLite's unix VFS. This is process-wide.
fn hook_stat() {
    let name = c"stat".as_ptr();
    // SAFETY: the default unix VFS lives for the process and both functions have
    // the signature of `stat`. Only the child process below calls this, before
    // it starts a second thread.
    unsafe {
        let vfs = ffi::sqlite3_vfs_find(std::ptr::null());
        let original = (*vfs).xGetSystemCall.unwrap()(vfs, name).unwrap();
        STAT.set(std::mem::transmute::<unsafe extern "C" fn(), Stat>(
            original,
        ))
        .unwrap();
        let hook = std::mem::transmute::<Stat, unsafe extern "C" fn()>(paused_stat);
        assert_eq!(
            (*vfs).xSetSystemCall.unwrap()(vfs, name, Some(hook)),
            ffi::SQLITE_OK
        );
    }
}

fn open_while_closing(path: &Path) {
    let closing = Connection::open(path).unwrap();
    closing
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(v)")
        .unwrap();
    hook_stat();
    let (paused, is_paused) = channel();
    let (done, finished) = channel();
    let (path, opened) = (path.to_owned(), done.clone());
    std::thread::spawn(move || {
        PAUSE.set(Some(paused));
        drop(Connection::open(path).unwrap());
        opened.send(()).unwrap();
    });
    std::thread::spawn(move || {
        is_paused.recv().unwrap();
        drop(closing);
        done.send(()).unwrap();
    });
    for _ in 0..2 {
        finished
            .recv_timeout(Duration::from_secs(5))
            .expect("SQLite deadlocked between an open and a close of one WAL file");
    }
}

#[test]
fn sqlite_open_during_the_last_wal_close_does_not_deadlock() {
    const CHILD: &str = "COGLET_TEST_SQLITE_DEADLOCK";
    if let Some(path) = std::env::var_os(CHILD) {
        open_while_closing(Path::new(&path));
        return;
    }
    // A child process: the hook and a deadlocked mutex would affect every test.
    let root = tempfile::tempdir().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(format!(
            "{module}::sqlite_open_during_the_last_wal_close_does_not_deadlock"
        ))
        .args(["--exact", "--nocapture"])
        .env(CHILD, root.path().join("deadlock.db"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
}
