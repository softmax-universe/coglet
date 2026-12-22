//! Symlinks below the store root never redirect an operation outside it.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use coglet_actors::CohortTag;
use coglet_skills::{ReadOnlySkillStore, SkillStore, StoreError, TreeChange};
use coglet_skills_host::{CaosTreeStore, SnapshotSkillsView, TreeDelta};
use tempfile::TempDir;

/// `tree/<link>` is a directory symlink to `outside/`, which holds `secret.json`.
fn linked(link: &str) -> (TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let (root, outside) = (dir.path().join("tree"), dir.path().join("outside"));
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.json"), b"secret").unwrap();
    let link = root.join(link);
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(&outside, link).unwrap();
    (dir, root, outside)
}

fn rejected<T: std::fmt::Debug>(r: Result<T, StoreError>) {
    match r {
        Err(StoreError::Backend(m)) => assert!(m.contains("symlink"), "{m}"),
        other => panic!("expected a symlink rejection, got {other:?}"),
    }
}

#[test]
fn read_through_a_symlinked_directory_is_rejected() {
    let (_dir, root, _) = linked("skills/git");
    rejected(CaosTreeStore::new(&root).get_raw("skills/git/secret.json"));
    rejected(SnapshotSkillsView::from_dir(&root).get_raw("skills/git/secret.json"));
}

#[test]
fn read_of_a_symlinked_file_is_rejected() {
    let (_dir, root, outside) = linked("skills/git");
    symlink(outside.join("secret.json"), root.join("skills/leaf.json")).unwrap();
    rejected(CaosTreeStore::new(&root).get_raw("skills/leaf.json"));
}

#[test]
fn write_through_a_symlinked_directory_is_rejected() {
    let (_dir, root, outside) = linked("skills/git");
    let mut s = CaosTreeStore::new(&root);
    rejected(s.put("skills/git/secret.json", b"overwritten"));
    rejected(s.put("skills/git/new/deeper.json", b"x"));
    assert_eq!(fs::read(outside.join("secret.json")).unwrap(), b"secret");
    assert!(!outside.join("new").exists());
}

#[test]
fn remove_through_a_symlinked_directory_is_rejected() {
    let (_dir, root, outside) = linked("skills/git");
    rejected(CaosTreeStore::new(&root).remove("skills/git/secret.json"));
    assert!(outside.join("secret.json").exists());
}

#[test]
fn a_delta_with_one_symlinked_path_applies_nothing() {
    let (_dir, root, outside) = linked("skills/git");
    let mut s = CaosTreeStore::new(&root);
    let ok = TreeChange {
        path: "skills/ok/a.json".into(),
        bytes: b"{}".to_vec(),
    };
    let delta = TreeDelta {
        upserted: vec![ok],
        removed: vec!["skills/git/secret.json".into()],
    };
    rejected(s.apply_lkg_delta(CohortTag::Lkg(1), &delta));
    assert!(!root.join("skills/ok").exists());
    assert!(outside.join("secret.json").exists());
}

#[test]
fn walk_prefixes_reached_through_a_symlink_are_rejected() {
    for link in ["skills", "local"] {
        let (_dir, root, _) = linked(link);
        let mut s = CaosTreeStore::new(&root);
        rejected(s.snapshot_records());
        rejected(s.rebuild_index());
        assert!(!root.join("index").exists());
    }
    // The stale-shard sweep walks `index/categories`, then removes what it finds.
    for link in ["index", "index/categories"] {
        let (_dir, root, outside) = linked(link);
        let shards = if link == "index" {
            outside.join("categories")
        } else {
            outside.clone()
        };
        fs::create_dir_all(&shards).unwrap();
        fs::write(shards.join("stale.json"), b"{}").unwrap();
        rejected(CaosTreeStore::new(&root).rebuild_index());
        assert!(shards.join("stale.json").exists());
    }
}

#[test]
fn a_symlinked_root_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(&real).unwrap();
    symlink(&real, dir.path().join("root")).unwrap();
    let mut s = CaosTreeStore::new(dir.path().join("root"));
    s.put("skills/git/pr.json", b"{}").unwrap();
    assert_eq!(s.get_raw("skills/git/pr.json").unwrap().unwrap(), b"{}");
    s.remove("skills/git/pr.json").unwrap();
    assert!(!real.join("skills/git/pr.json").exists());
}
