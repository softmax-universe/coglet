//! `SnapshotSkillsView` parity with `SkillsEngine` over every snapshot flavour, incl. tombstones.

mod common;

use std::collections::BTreeMap;

use coglet_skills::{
    MemStore, ReadOnlySkillStore, SearchRequest, SkillStore, SkillsEngine, SkillsIn,
    TOMBSTONE_BYTES,
};
use coglet_skills_host::{CaosTreeStore, SnapshotSkillsView};
use common::{put, rec};

/// `MemStore` with a few skills, an override, a dependency and an alias.
fn corpus() -> MemStore {
    let mut s = MemStore::new();
    put(&mut s, "git/pr", &[]);
    put(&mut s, "git/merge", &["git/pr"]);
    put(&mut s, "web/fetch", &[]);
    SkillsEngine::new()
        .put_skill(&mut s, rec("local/web/fetch", &[]), None)
        .unwrap();
    SkillsEngine::new()
        .rename_or_merge(&mut s, "git/oldpr", "git/pr")
        .unwrap();
    s
}

fn hex_files(prefix: &str, files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(p, b)| (format!("{prefix}{p}"), hex::encode(b)))
        .collect()
}

fn runtime_snapshot(data: &BTreeMap<String, Vec<u8>>) -> coglet_runtime::Snapshot {
    coglet_runtime::Snapshot::new(hex_files("/data/", data)).unwrap()
}

fn fs_snapshot(data: &BTreeMap<String, Vec<u8>>) -> coglet_fs::Snapshot {
    coglet_fs::Snapshot::from_files(
        data.iter()
            .map(|(p, b)| (format!("/data/{p}"), b.clone()))
            .collect(),
    )
    .unwrap()
}

fn req(q: &str) -> SearchRequest {
    SearchRequest {
        query: q.into(),
        ..Default::default()
    }
}

/// Runs every query against the reference store and asserts `view` answers identically.
fn assert_parity(view: &mut SnapshotSkillsView, reference: &mut MemStore) {
    let e = SkillsEngine::new();
    assert_eq!(view.summary().unwrap(), e.summary(reference).unwrap());
    for q in ["", "pr", "fetch", "merge things", "nomatch-xyz"] {
        assert_eq!(
            view.search(&req(q)).unwrap(),
            e.search(reference, &req(q)).unwrap(),
            "{q}"
        );
    }
    for p in ["git/pr", "git/oldpr", "web/fetch", "local/web/fetch"] {
        assert_eq!(view.read(p).unwrap(), e.read(reference, p).unwrap(), "{p}");
    }
    assert!(view.read("git/missing").is_err());
    assert_eq!(
        view.resolve_deps("git/merge").unwrap(),
        e.resolve_deps(reference, "git/merge").unwrap()
    );
}

#[test]
fn all_three_views_match_the_engine_over_the_same_corpus() {
    let mut reference = corpus();
    let data = reference.files.clone();

    let rt = runtime_snapshot(&data);
    assert_parity(
        &mut SnapshotSkillsView::from_runtime_snapshot(&rt),
        &mut reference,
    );

    let fs = fs_snapshot(&data);
    assert_parity(
        &mut SnapshotSkillsView::from_fs_snapshot(&fs),
        &mut reference,
    );

    let dir = tempfile::tempdir().unwrap();
    let mut tree = CaosTreeStore::new(dir.path());
    for (p, b) in &data {
        tree.put(p, b).unwrap();
    }
    assert_parity(
        &mut SnapshotSkillsView::from_dir(dir.path()),
        &mut reference,
    );
}

#[test]
fn queries_return_telemetry_deltas_ready_for_a_batched_flush() {
    let mut reference = corpus();
    let mut view = SnapshotSkillsView::from_runtime_snapshot(&runtime_snapshot(&reference.files));
    let (hits, d1) = view.search(&req("merge")).unwrap();
    assert_eq!(d1.search_hits.len(), hits.len());
    let (_, d2) = view.read("git/pr").unwrap();
    assert_eq!(d2.reads, ["git/pr"]);
    let (_, d3) = view.search(&req("zzzz-no-such")).unwrap();
    assert_eq!(d3.miss.as_deref(), Some("zzzz-no-such"));
    match SnapshotSkillsView::batch(vec![d1.clone(), d2, d3]) {
        SkillsIn::RecordQueryBatch { deltas } => assert_eq!(deltas.len(), 3),
        other => panic!("{other:?}"),
    }
    // The view never mutates the corpus.
    let before = reference.files.clone();
    let _ = view.read("git/pr").unwrap();
    assert_eq!(reference.files, before);
}

/// Overlay (`/data`) over an immutable packaged base (`/code/skills-base`).
fn layered(base: &MemStore, overlay: &MemStore) -> (coglet_runtime::Snapshot, coglet_fs::Snapshot) {
    let mut hex_map = hex_files("/code/skills-base/", &base.files);
    hex_map.extend(hex_files("/data/", &overlay.files));
    let rt = coglet_runtime::Snapshot::new(hex_map).unwrap();
    let mut raw: BTreeMap<String, Vec<u8>> = base
        .files
        .iter()
        .map(|(p, b)| (format!("/code/skills-base/{p}"), b.clone()))
        .collect();
    raw.extend(
        overlay
            .files
            .iter()
            .map(|(p, b)| (format!("/data/{p}"), b.clone())),
    );
    (rt, coglet_fs::Snapshot::from_files(raw).unwrap())
}

#[test]
fn tombstones_in_data_shadow_the_packaged_base_and_a_true_miss_falls_through() {
    // Base ships git/pr and git/merge (plus their indexes).
    let mut base = MemStore::new();
    put(&mut base, "git/pr", &[]);
    put(&mut base, "git/merge", &[]);
    // The overlay tombstones git/pr's record file only; git/merge is a true miss in /data.
    let mut overlay = MemStore::new();
    overlay.put("skills/git/pr.json", TOMBSTONE_BYTES).unwrap();
    let (rt, fs) = layered(&base, &overlay);

    for mut view in [
        SnapshotSkillsView::from_runtime_snapshot(&rt),
        SnapshotSkillsView::from_fs_snapshot(&fs),
    ] {
        // Raw read sees the tombstone, never the base bytes.
        assert_eq!(
            view.get_raw("skills/git/pr.json").unwrap().unwrap(),
            TOMBSTONE_BYTES
        );
        assert_eq!(view.get("skills/git/pr.json").unwrap(), None);
        // A path absent from /data falls through to the base.
        assert_eq!(
            view.get("skills/git/merge.json").unwrap(),
            base.files.get("skills/git/merge.json").cloned()
        );
        // The engine, on top of the layered view, agrees with the same overlay on a MemStore.
        let mut reference = coglet_skills::OverlayStore::new(base.clone(), overlay.clone());
        let e = SkillsEngine::new();
        assert!(view.read("git/pr").is_err());
        assert!(e.read(&mut reference, "git/pr").is_err());
        assert_eq!(
            view.read("git/merge").unwrap(),
            e.read(&mut reference, "git/merge").unwrap()
        );
    }
}

#[test]
fn unreadable_or_missing_files_behave_like_absent_state() {
    let rt = coglet_runtime::Snapshot::new(BTreeMap::new()).unwrap();
    let mut view = SnapshotSkillsView::from_runtime_snapshot(&rt);
    assert_eq!(view.get_raw("index/summary.json").unwrap(), None);
    assert_eq!(view.summary().unwrap().0, Default::default());
    // Path guard applies to views too.
    assert!(view.get_raw("../x").is_err());
    let dir = tempfile::tempdir().unwrap();
    let mut dview = SnapshotSkillsView::from_dir(dir.path());
    assert_eq!(dview.get_raw("skills/a/b.json").unwrap(), None);
    assert!(dview.get_raw("/etc/passwd").is_err());
}
