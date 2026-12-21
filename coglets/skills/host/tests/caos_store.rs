//! `CaosTreeStore` acceptance: rebuild determinism, path guard, cohort-isolated delta application.

mod common;

use std::collections::BTreeMap;
use std::fs;

use coglet_actors::{CohortTag, CorpusRev, OptOut};
use coglet_skills::{
    ReadOnlySkillStore, SearchRequest, SkillStatus, SkillStore, SkillsIn, SkillsOut, StoreError,
    TreeChange,
};
use coglet_skills_host::{CaosTreeStore, SnapshotSkillsView, TreeDelta};
use common::{put, rec};

/// Every file under `root` as `rel -> bytes`, for whole-tree equality.
fn dump(root: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    fn go(base: &std::path::Path, dir: &std::path::Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                go(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

#[test]
fn put_get_remove_roundtrip_creates_parents_and_leaves_no_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    assert_eq!(s.get_raw("skills/git/pr.json").unwrap(), None);
    s.put("skills/git/pr.json", b"{\"a\":1}").unwrap();
    assert!(dir.path().join("skills/git/pr.json").is_file());
    assert_eq!(
        s.get_raw("skills/git/pr.json").unwrap().unwrap(),
        b"{\"a\":1}"
    );
    s.put("skills/git/pr.json", b"{\"a\":2}").unwrap();
    assert_eq!(s.get("skills/git/pr.json").unwrap().unwrap(), b"{\"a\":2}");
    s.remove("skills/git/pr.json").unwrap();
    assert_eq!(s.get_raw("skills/git/pr.json").unwrap(), None);
    // Removing an absent file (and one below a file) is not an error.
    s.remove("skills/git/pr.json").unwrap();
    s.put("a/b", b"x").unwrap();
    s.remove("a/b/c").unwrap();
    assert_eq!(s.get_raw("a/b/c").unwrap(), None);
    for (rel, _) in dump(dir.path()) {
        assert!(!rel.contains(".tmp-"), "temp file leaked: {rel}");
    }
}

#[test]
fn path_traversal_and_reserved_names_are_rejected_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside.txt");
    let root = dir.path().join("tree");
    fs::create_dir_all(&root).unwrap();
    let mut s = CaosTreeStore::new(&root);
    let bad = [
        "../outside.txt",
        "skills/../../outside.txt",
        "/etc/passwd",
        "/abs.json",
        ".git/config",
        "skills/.git/config",
        ".GIT/hooks/x",
        "a//b",
        "./a",
        "a/./b",
        "a/b/",
        "",
        "a\0b",
        "a\nb",
        "a\\b",
        "..",
    ];
    for p in bad {
        assert!(
            matches!(s.put(p, b"x"), Err(StoreError::Backend(_))),
            "put {p:?}"
        );
        assert!(
            matches!(s.get_raw(p), Err(StoreError::Backend(_))),
            "get {p:?}"
        );
        assert!(
            matches!(s.remove(p), Err(StoreError::Backend(_))),
            "remove {p:?}"
        );
    }
    assert!(!outside.exists());
    assert!(
        dump(&root).is_empty(),
        "no file may be created by rejected writes"
    );
    // `.gitignore`-style names are fine: only the exact `.git` segment is reserved.
    s.put("skills/a/.gitkeep.json", b"{}").unwrap();
}

#[test]
fn rebuild_index_matches_engine_maintained_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    put(&mut s, "git/pr", &[]);
    put(&mut s, "git/merge", &["git/pr"]);
    put(&mut s, "web/fetch", &[]);
    // A live local override and a quarantined skill.
    coglet_skills::SkillsEngine::new()
        .put_skill(&mut s, rec("local/web/fetch", &[]), None)
        .unwrap();
    let mut q = rec("web/old", &[]);
    q.status = SkillStatus::Quarantined;
    coglet_skills::SkillsEngine::new()
        .put_skill(&mut s, q, None)
        .unwrap();
    let engine_made = dump(dir.path());

    let summary = s.rebuild_index().unwrap();
    assert_eq!(summary.total_active, 3);
    assert_eq!(summary.quarantined, 1);
    assert_eq!(summary.categories.get("git"), Some(&2));
    assert_eq!(summary.categories.get("web"), Some(&1));
    assert_eq!(
        dump(dir.path()),
        engine_made,
        "rebuild over an already-consistent tree must be a byte-identical no-op"
    );
}

/// Simulates a Git merge: record files appear / disappear / change without the engine's help, in a
/// different order on each replica. Both replicas must converge on byte-identical indexes.
#[test]
fn rebuild_index_is_deterministic_after_out_of_band_edits_and_merges() {
    let seed_files: Vec<(&str, coglet_skills::SkillRecord)> = vec![
        ("skills/git/pr.json", rec("git/pr", &[])),
        ("skills/git/merge.json", rec("git/merge", &["git/pr"])),
        ("skills/web/fetch.json", rec("web/fetch", &[])),
        ("skills/web/parse.json", rec("web/parse", &["web/fetch"])),
        ("local/git/pr.json", rec("local/git/pr", &[])),
    ];
    let build = |order: &[usize]| {
        let dir = tempfile::tempdir().unwrap();
        let mut s = CaosTreeStore::new(dir.path());
        for &i in order {
            let (rel, r) = &seed_files[i];
            s.put(rel, &r.encode().unwrap()).unwrap();
        }
        // Stale, wrong indexes left behind by the merge base.
        s.put(
            "index/summary.json",
            b"{\"total_active\":99,\"categories\":{},\"degraded\":0,\"quarantined\":0}",
        )
        .unwrap();
        s.put("index/categories/ghost.json", b"{\"entries\":[]}")
            .unwrap();
        s.put("index/categories/git.002.json", b"{\"entries\":[]}")
            .unwrap();
        // A concurrent edit replaces one record and deletes another.
        let mut changed = rec("web/parse", &["web/fetch"]);
        changed.revision = 2;
        changed.title = "Parse v2".into();
        s.put("skills/web/parse.json", &changed.encode().unwrap())
            .unwrap();
        s.remove("skills/git/merge.json").unwrap();
        let summary = s.rebuild_index().unwrap();
        (dir, summary)
    };
    let (a, sa) = build(&[0, 1, 2, 3, 4]);
    let (b, sb) = build(&[4, 3, 2, 1, 0]);
    assert_eq!(sa, sb);
    assert_eq!(sa.total_active, 3, "git/pr, web/fetch, web/parse");
    let (da, db) = (dump(a.path()), dump(b.path()));
    assert_eq!(da, db, "replicas must converge byte-for-byte");
    assert!(
        !da.contains_key("index/categories/ghost.json"),
        "stale shard removed"
    );
    assert!(
        !da.contains_key("index/categories/git.002.json"),
        "stale spill shard removed"
    );
    let graph = String::from_utf8(da["index/dep_graph.json"].clone()).unwrap();
    assert_eq!(graph, r#"{"web/parse":["web/fetch"]}"#);

    // A second rebuild is a no-op, and the engine can read the rebuilt tree.
    let mut again = CaosTreeStore::new(a.path());
    again.rebuild_index().unwrap();
    assert_eq!(dump(a.path()), da);
    let mut view = SnapshotSkillsView::from_dir(a.path());
    let (hits, _) = view
        .search(&SearchRequest {
            query: "parse".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry.canonical_path, "web/parse");
    assert_eq!(hits[0].entry.title, "Parse v2");
}

#[test]
fn rebuild_index_validates_before_writing_anything() {
    // Misplaced record (file path disagrees with record address).
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    s.put(
        "skills/git/pr.json",
        &rec("git/other", &[]).encode().unwrap(),
    )
    .unwrap();
    assert!(matches!(s.rebuild_index(), Err(StoreError::Corrupt(_))));
    assert!(!dir.path().join("index").exists());

    // Garbage JSON.
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    s.put("skills/git/pr.json", b"{not json").unwrap();
    assert!(matches!(s.rebuild_index(), Err(StoreError::Corrupt(_))));

    // Dependency cycle introduced by a merge.
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    s.put("skills/k/a.json", &rec("k/a", &["k/b"]).encode().unwrap())
        .unwrap();
    s.put("skills/k/b.json", &rec("k/b", &["k/a"]).encode().unwrap())
        .unwrap();
    match s.rebuild_index() {
        Err(StoreError::Corrupt(m)) => assert!(m.contains("cycle"), "{m}"),
        other => panic!("expected cycle, got {other:?}"),
    }
    assert!(!dir.path().join("index").exists());

    // Dependency chain deeper than the engine allows (5 edges).
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    let names = ["k/a", "k/b", "k/c", "k/d", "k/e", "k/f"];
    for (i, n) in names.iter().enumerate() {
        let deps: Vec<&str> = names.get(i + 1).into_iter().copied().collect();
        let rel = format!("skills/{n}.json");
        s.put(&rel, &rec(n, &deps).encode().unwrap()).unwrap();
    }
    assert!(matches!(s.rebuild_index(), Err(StoreError::Corrupt(_))));

    // Bad alias table: self alias, unresolved chain, invalid path.
    for table in [
        r#"{"git/pr":"git/pr"}"#,
        r#"{"a/b":"c/d","c/d":"e/f"}"#,
        r#"{"Bad":"c/d"}"#,
        r#"{"a/b":"c/d","a/b":"e/f"}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut s = CaosTreeStore::new(dir.path());
        s.put("aliases/redirects.json", table.as_bytes()).unwrap();
        assert!(
            matches!(s.rebuild_index(), Err(StoreError::Corrupt(_))),
            "{table}"
        );
    }
}

#[test]
fn rebuild_index_on_an_empty_tree_yields_an_empty_summary() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    let sum = s.rebuild_index().unwrap();
    assert_eq!(sum.total_active, 0);
    assert_eq!(s.get("index/categories.json").unwrap().unwrap(), b"[]");
}

fn upsert_delta() -> TreeDelta {
    TreeDelta {
        upserted: vec![TreeChange {
            path: "skills/git/pr.json".into(),
            bytes: rec("git/pr", &[]).encode().unwrap(),
        }],
        removed: vec!["skills/old/gone.json".into()],
    }
}

#[test]
fn apply_lkg_delta_mutates_but_canary_delta_never_touches_the_live_tree() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    s.put("skills/old/gone.json", b"{}").unwrap();
    let before = dump(dir.path());

    for canary in [CohortTag::Canary(1), CohortTag::Canary(7)] {
        assert!(!s.apply_lkg_delta(canary, &upsert_delta()).unwrap());
        assert_eq!(dump(dir.path()), before, "canary delta must be isolated");
    }

    assert!(
        s.apply_lkg_delta(CohortTag::Lkg(3), &upsert_delta())
            .unwrap()
    );
    let after = dump(dir.path());
    assert!(after.contains_key("skills/git/pr.json"));
    assert!(!after.contains_key("skills/old/gone.json"));
    // Empty LKG delta applies nothing.
    assert!(
        !s.apply_lkg_delta(CohortTag::Lkg(3), &TreeDelta::default())
            .unwrap()
    );
}

#[test]
fn apply_opt_output_routes_by_cohort_tag_and_ignores_non_delta_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    let d = upsert_delta();
    let delta_out = |tag: CohortTag| -> OptOut<SkillsOut> {
        OptOut::Domain {
            variant_tag: tag,
            out: SkillsOut::TreeDelta {
                upserted: d.upserted.clone(),
                removed: d.removed.clone(),
            },
        }
    };
    assert!(
        !s.apply_opt_output(&delta_out(CohortTag::Canary(2)))
            .unwrap()
    );
    assert!(dump(dir.path()).is_empty());
    // Other domain outputs and graduations never write.
    let ack: OptOut<SkillsOut> = OptOut::Domain {
        variant_tag: CohortTag::Lkg(0),
        out: SkillsOut::Ack,
    };
    assert!(!s.apply_opt_output(&ack).unwrap());
    let grad: OptOut<SkillsOut> = OptOut::Graduate(());
    assert!(!s.apply_opt_output(&grad).unwrap());
    assert!(dump(dir.path()).is_empty());
    assert!(s.apply_opt_output(&delta_out(CohortTag::Lkg(0))).unwrap());
    assert!(dir.path().join("skills/git/pr.json").is_file());
}

#[test]
fn a_delta_with_one_illegal_path_applies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    let delta = TreeDelta {
        upserted: vec![
            TreeChange {
                path: "skills/ok/a.json".into(),
                bytes: b"{}".to_vec(),
            },
            TreeChange {
                path: "../escape.json".into(),
                bytes: b"{}".to_vec(),
            },
        ],
        removed: vec![],
    };
    assert!(s.apply_lkg_delta(CohortTag::Lkg(1), &delta).is_err());
    assert!(
        dump(dir.path()).is_empty(),
        "validation precedes the first write"
    );
}

#[test]
fn boot_sync_and_snapshot_diff_report_record_changes_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = CaosTreeStore::new(dir.path());
    put(&mut s, "git/pr", &[]);
    assert_eq!(
        s.build_boot_sync(CorpusRev("abc123".into())).unwrap(),
        SkillsIn::BootSync {
            rev: "abc123".into()
        }
    );
    let snap = s.snapshot_records().unwrap();
    assert_eq!(snap.keys().collect::<Vec<_>>(), ["skills/git/pr.json"]);

    // Nothing changed (index / stats churn is not a corpus change).
    s.put("index/telemetry.json", b"{}").unwrap();
    assert_eq!(
        s.diff_since_snapshot(CorpusRev("r2".into()), &snap)
            .unwrap(),
        SkillsIn::NotifyCorpusUpdated {
            rev: "r2".into(),
            source_changed: false
        }
    );

    put(&mut s, "git/merge", &[]);
    assert_eq!(
        s.diff_since_snapshot(CorpusRev("r3".into()), &snap)
            .unwrap(),
        SkillsIn::NotifyCorpusUpdated {
            rev: "r3".into(),
            source_changed: true
        }
    );
    let (up, rm) = s.diff_against(&snap).unwrap();
    assert_eq!(
        up.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
        ["skills/git/merge.json"]
    );
    assert!(rm.is_empty());

    s.remove("skills/git/pr.json").unwrap();
    let (_, rm) = s.diff_against(&snap).unwrap();
    assert_eq!(rm, ["skills/git/pr.json"]);
}
