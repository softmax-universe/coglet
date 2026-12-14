//! Real SQLite sync-budget and injected I/O failure controls. Linux's test-only
//! preload keeps the production SQLite VFS/durability path intact.
#[cfg(target_os = "linux")]
mod linux {
    use coglet_hub::Store;
    use std::{path::Path, process::Command, time::Instant};

    #[test]
    fn store_open_child() {
        let Ok(path) = std::env::var("COGLET_STORE_CHILD_DB") else {
            return;
        };
        let active = std::env::var("COGLET_STORE_SYNC_ACTIVE").unwrap();
        std::fs::write(&active, b"measuring").unwrap();
        let start = Instant::now();
        let opened = Store::open(&path);
        let elapsed = start.elapsed();
        std::fs::remove_file(active).unwrap();
        eprintln!("STORE_OPEN_ELAPSED_US {}", elapsed.as_micros());
        if std::env::var_os("COGLET_STORE_SYNC_FAIL").is_some() {
            assert!(
                opened.is_err(),
                "injected real sync failure must refuse open"
            );
        } else {
            let _store = opened.unwrap();
            let db = rusqlite::Connection::open(path).unwrap();
            let mode: String = db
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            // synchronous is connection-local; Store's setting is checked by its
            // unit test, not inferred from this independent connection.
        }
    }

    fn child(library: &Path, db: &Path, fail: Option<usize>) -> (usize, String) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "store_startup::linux::store_open_child",
                "--nocapture",
            ])
            .env("LD_PRELOAD", library)
            .env("COGLET_STORE_SYNC_DELAY_MS", "10")
            .env("COGLET_STORE_CHILD_DB", db)
            .env("COGLET_STORE_SYNC_ACTIVE", db.with_extension("active"))
            .env_remove("COGLET_STORE_SYNC_FAIL");
        if let Some(call) = fail {
            command.env("COGLET_STORE_SYNC_FAIL", call.to_string());
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            output.status.success(),
            "{stderr}\n{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let calls = stderr
            .lines()
            .filter(|line| line.starts_with("STORE_OPEN_SYNC "))
            .count();
        assert!(
            stderr.contains("STORE_OPEN_ELAPSED_US "),
            "child measurement missing: {stderr}"
        );
        (calls, stderr)
    }

    #[test]
    fn store_open_has_constant_sync_budget_and_propagates_sync_failure() {
        assert!(
            std::env::var_os("LD_PRELOAD").is_none(),
            "refusing nested preload"
        );
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("store_sync.so");
        let status = Command::new("cc")
            .args([
                "-shared", "-fPIC", "-std=c11", "-Wall", "-Wextra", "-Werror", "-o",
            ])
            .arg(&library)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/store_startup_sync.c"))
            .args(["-ldl", "-pthread"])
            .status()
            .unwrap();
        assert!(status.success());
        let db = dir.path().join("kernel.db");
        let (cold, log) = child(&library, &db, None);
        eprintln!("cold Store::open: {cold} syncs\n{log}");
        // Includes WAL mode setup and the single FULL schema transaction. With
        // 10ms injected per real sync, <=8 bounds injected startup cost to 80ms
        // without a flaky wall-clock limit on a shared CI host.
        assert!(cold > 0, "preload must observe actual SQLite syncs");
        assert!(
            cold <= 8,
            "schema initialization amplified durable syncs: {cold}"
        );
        let file_syncs: Vec<usize> = log
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                if fields.next()? != "STORE_OPEN_SYNC" {
                    return None;
                }
                let call = fields.next()?.parse().ok()?;
                let path = fields.next()?;
                [".db", ".db-wal", ".db-journal"]
                    .iter()
                    .any(|suffix| path.ends_with(suffix))
                    .then_some(call)
            })
            .collect();
        assert!(!file_syncs.is_empty());
        let (warm, log) = child(&library, &db, None);
        eprintln!("warm Store::open: {warm} syncs\n{log}");
        assert!(warm <= 4, "reopen amplified durable syncs: {warm}");
        // Fault every database/journal/WAL sync, including schema COMMIT.
        // Directory fsync errors are intentionally best-effort inside SQLite;
        // they remain counted in the budget but are not an error-return oracle.
        for call in file_syncs {
            let path = dir.path().join(format!("fault-{call}.db"));
            child(&library, &path, Some(call));
            let observer = rusqlite::Connection::open(&path).unwrap();
            assert_eq!(
                observer
                    .query_row(
                        "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
                        [],
                        |r| r.get::<_, u32>(0)
                    )
                    .unwrap(),
                0,
                "failed schema commit escaped at sync {call}"
            );
            drop(observer);
            Store::open(&path).unwrap();
            let db = rusqlite::Connection::open(&path).unwrap();
            assert_eq!(
                db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "ok"
            );
        }
    }
}
