use coglet_fs::{DiskStore, Snapshot};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
fn snapshot(new: bool) -> Snapshot {
    let word = if new { b"new" } else { b"old" };
    Snapshot::from_files(BTreeMap::from([
        ("/code/step.wasm".into(), b"code".to_vec()),
        ("/data/a".into(), [word.as_slice(), b" private A"].concat()),
        ("/data/b".into(), [word.as_slice(), b" private B"].concat()),
        (
            "/logs/a".into(),
            [
                b"old log A\n".as_slice(),
                if new { b"new log A\n" } else { b"" },
            ]
            .concat(),
        ),
        (
            "/logs/nested/b".into(),
            [
                b"old log B\n".as_slice(),
                if new { b"new log B\n" } else { b"" },
            ]
            .concat(),
        ),
    ]))
    .unwrap()
}
fn child(kind: &str, path: &Path, stage: usize) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_worker", "--ignored", "--nocapture"])
        .env("COGLET_FS_CRASH_KIND", kind)
        .env("COGLET_FS_CRASH_PATH", path)
        .env("COGLET_FS_CRASH_STAGE", stage.to_string())
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(86),
        "child never reached crash stage {stage}: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
#[ignore = "subprocess target; invoked by crash matrix parents"]
fn crash_worker() {
    let kind = std::env::var("COGLET_FS_CRASH_KIND").unwrap();
    let path = std::env::var("COGLET_FS_CRASH_PATH").unwrap();
    let stage: usize = std::env::var("COGLET_FS_CRASH_STAGE")
        .unwrap()
        .parse()
        .unwrap();
    let mut seen = 0;
    let mut crash = || {
        seen += 1;
        if seen == stage {
            std::process::exit(86);
        }
        Ok(())
    };
    match kind.as_str() {
        "disk" => {
            DiskStore::open(&path)
                .unwrap()
                .flush_with(&snapshot(true), Some(&snapshot(false).tree_hash()), |_| {
                    crash()
                })
                .unwrap();
        }
        "initial" => {
            DiskStore::open(&path)
                .unwrap()
                .flush_with(&snapshot(true), None, |_| crash())
                .unwrap();
        }
        "hash" => {
            println!("TREE_HASH={}", snapshot(true).tree_hash());
            std::process::exit(86);
        }
        _ => panic!("unknown worker mode"),
    }
    panic!("crash point not reached");
}
#[test]
fn stable_hash_across_independent_processes_and_insertion_order() {
    for _ in 0..3 {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_worker", "--ignored", "--nocapture"])
            .env("COGLET_FS_CRASH_KIND", "hash")
            .env("COGLET_FS_CRASH_PATH", "unused")
            .env("COGLET_FS_CRASH_STAGE", "0")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(86));
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains(&format!("TREE_HASH={}", snapshot(true).tree_hash()))
        );
    }
    let mut tx = Snapshot::default().transaction();
    let entries: Vec<_> = snapshot(true)
        .files()
        .map(|(p, b)| (p.to_owned(), b.to_vec()))
        .collect();
    // All mounts are trusted bootstrap data; reconstruct reverse insertion via map.
    let reverse = Snapshot::from_files(entries.into_iter().rev().collect()).unwrap();
    assert_eq!(reverse.tree_hash(), snapshot(true).tree_hash());
    tx.write("/data/different", b"x").unwrap();
    assert_ne!(tx.snapshot().tree_hash(), reverse.tree_hash());
}
#[test]
fn disk_crash_at_every_flush_point_recovers_old_or_new_never_mixed() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    let old = snapshot(false);
    let new = snapshot(true);
    store.flush(&old, None).unwrap();
    let mut points = Vec::new();
    store
        .flush_with(&new, Some(&old.tree_hash()), |p| {
            points.push(p);
            Ok(())
        })
        .unwrap();
    for stage in 1..=points.len() {
        let dir = tempfile::tempdir().unwrap();
        let store = DiskStore::open(dir.path()).unwrap();
        store.flush(&old, None).unwrap();
        child("disk", dir.path(), stage);
        let recovered = store.recover().unwrap().unwrap();
        assert!(
            recovered.export() == old.export() || recovered.export() == new.export(),
            "mixed tree at {stage}: {:?}",
            points[stage - 1]
        );
        // Orphans never block a subsequent checkpoint/restart.
        store.flush(&new, Some(&recovered.tree_hash())).unwrap();
        assert_eq!(store.recover().unwrap().unwrap().export(), new.export());
    }
    println!(
        "disk replacement process-crash points: {} {points:?}",
        points.len()
    );
}
#[test]
fn disk_first_checkpoint_crashes_recover_none_or_complete_new_tree() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    let new = snapshot(true);
    let mut count = 0;
    store
        .flush_with(&new, None, |_| {
            count += 1;
            Ok(())
        })
        .unwrap();
    for stage in 1..=count {
        let dir = tempfile::tempdir().unwrap();
        DiskStore::open(dir.path()).unwrap();
        child("initial", dir.path(), stage);
        if let Some(recovered) = DiskStore::open(dir.path()).unwrap().recover().unwrap() {
            assert_eq!(recovered.export(), new.export());
        }
    }
    println!("disk initial process-crash points: {count}");
}
#[test]
fn disk_conflicts_corruption_and_deduplicated_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    assert!(store.recover().unwrap().is_none());
    let old = snapshot(false);
    let hash = store.flush(&old, None).unwrap();
    assert!(store.flush(&snapshot(true), None).is_err());
    assert_eq!(store.recover().unwrap().unwrap().tree_hash(), hash);
    store.flush(&old, Some(&hash)).unwrap();
    assert_eq!(fs::read_dir(dir.path().join("blobs")).unwrap().count(), 5);
    fs::write(
        dir.path()
            .join("blobs")
            .join(old.blob_hash("/data/a").unwrap()),
        b"corrupt",
    )
    .unwrap();
    assert!(store.recover().is_err());
    assert!(store.flush(&old, Some(&hash)).is_err());
}
#[test]
fn disk_rejects_corrupt_tree_pointer_and_missing_blob() {
    for target in ["tree", "pointer", "missing"] {
        let dir = tempfile::tempdir().unwrap();
        let store = DiskStore::open(dir.path()).unwrap();
        let old = snapshot(false);
        let hash = store.flush(&old, None).unwrap();
        match target {
            "tree" => fs::write(dir.path().join("trees").join(&hash), b"{}").unwrap(),
            "pointer" => fs::write(dir.path().join("CURRENT"), b"../../escape").unwrap(),
            _ => fs::remove_file(
                dir.path()
                    .join("blobs")
                    .join(old.blob_hash("/data/a").unwrap()),
            )
            .unwrap(),
        }
        assert!(store.recover().is_err(), "{target}");
    }
}
#[test]
fn disk_io_failure_does_not_publish_new_tree() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    let old = snapshot(false);
    store.flush(&old, None).unwrap();
    assert!(
        store
            .flush_with(&snapshot(true), Some(&old.tree_hash()), |_| Err(
                std::io::Error::other("injected ENOSPC")
            ))
            .is_err()
    );
    assert_eq!(store.recover().unwrap().unwrap().export(), old.export());
}
#[test]
fn concurrent_disk_writers_have_exactly_one_cas_winner() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskStore::open(dir.path()).unwrap();
    let old = snapshot(false);
    store.flush(&old, None).unwrap();
    let mut threads = Vec::new();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    for i in 0..4 {
        let path = dir.path().to_owned();
        let old = old.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            let mut tx = old.transaction();
            tx.write("/data/winner", &[i]).unwrap();
            let store = DiskStore::open(path).unwrap();
            barrier.wait();
            store.flush(&tx.commit(), Some(&old.tree_hash())).is_ok()
        }));
    }
    let wins = threads
        .into_iter()
        .map(|t| usize::from(t.join().unwrap()))
        .sum::<usize>();
    assert_eq!(wins, 1);
    assert!(
        store
            .recover()
            .unwrap()
            .unwrap()
            .read("/data/winner")
            .is_ok()
    );
}
