//! Engine, model and store acceptance tests for `coglet-skills`.

use std::collections::BTreeMap;

use coglet_skills::engine::{DEP_GRAPH_PATH, REDIRECTS_PATH};
use coglet_skills::{
    EngineError, HealthStatus, MemStore, Outcome, OutcomeResult, OverlayStore, ReadOnlySkillStore,
    ScopeProfile, SearchRequest, SkillKind, SkillOrigin, SkillPath, SkillRecord, SkillStats,
    SkillStatus, SkillStore, SkillsEngine, TOMBSTONE_BYTES, Telemetry,
};

fn rec(path: &str, deps: &[&str]) -> SkillRecord {
    let sp = SkillPath::parse(path).unwrap();
    SkillRecord {
        path: path.to_owned(),
        canonical_path: sp.canonical_path().to_owned(),
        category: sp.category().to_owned(),
        title: format!("Title {}", sp.canonical_path().replace('/', " ")),
        description: format!("does {} things", sp.canonical_path().replace('/', " ")),
        tags: vec![],
        kind: SkillKind::Recipe,
        params_schema: serde_json::json!({"type":"object","properties":{}}),
        scope: ScopeProfile::default(),
        optional_ops: vec![],
        deps: deps.iter().map(|d| (*d).to_owned()).collect(),
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: None,
        runtime_target: None,
        inline_payload: Some("payload".into()),
    }
}

fn put<S: SkillStore>(e: &SkillsEngine, s: &mut S, path: &str, deps: &[&str]) {
    e.put_skill(s, rec(path, deps), None).unwrap();
}

fn outcome(path: &str, rev: u64, seq: u64, ok: bool) -> Outcome {
    Outcome {
        path: path.into(),
        revision: rev,
        episode: 1,
        call_seq: seq,
        success: ok,
        aborted: false,
        score_permille: if ok { 800 } else { -500 },
        duration_ms: 10,
        error_kind: if ok { None } else { Some("boom".into()) },
        step: seq,
    }
}

// ------------------------------------------------------------------ paths & records

#[test]
fn skill_path_grammar_and_local_override_namespace() {
    for ok in [
        "git/pr",
        "git/pr/open",
        "a1/b_2-c",
        "local/git/pr",
        "local/git/pr/open",
    ] {
        SkillPath::parse(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    for bad in [
        "git",
        "local/git",
        "local",
        "Git/pr",
        "git//pr",
        "git/pr/a/b",
        "1git/pr",
        "git/Pr",
        "local/local/x",
        "git/pr/",
        "/git/pr",
        "git/p r",
    ] {
        assert!(SkillPath::parse(bad).is_err(), "{bad} must be rejected");
    }
    // `local` alone as segment 0 of a canonical path is forbidden.
    assert!(SkillPath::canonical("local/x").is_err());
    let long = format!("a/{}", "b".repeat(64));
    assert!(SkillPath::parse(&long).is_ok());
    assert!(SkillPath::parse(&format!("a/{}", "b".repeat(65))).is_err());
    let sp = SkillPath::parse("local/git/pr/open").unwrap();
    assert!(sp.is_local());
    assert_eq!(sp.category(), "git");
    assert_eq!(sp.canonical_path(), "git/pr/open");
    assert_eq!(sp.record_file(), "local/git/pr/open.json");
    assert_eq!(
        SkillPath::parse("git/pr").unwrap().record_file(),
        "skills/git/pr.json"
    );
}

#[test]
fn record_validation_enforces_kind_hash_schema_and_bounds() {
    let mut r = rec("git/pr", &[]);
    r.validate().unwrap();
    r.kind = SkillKind::Script;
    assert!(r.validate().is_err(), "Script needs code_sha256");
    r.inline_payload = None;
    r.code_sha256 = Some(format!("sha256:{}", "a".repeat(64)));
    r.validate().unwrap();
    r.code_sha256 = Some(format!("sha256:{}", "A".repeat(64)));
    assert!(r.validate().is_err(), "uppercase hex rejected");
    let mut r = rec("git/pr", &[]);
    r.code_sha256 = Some(format!("sha256:{}", "a".repeat(64)));
    assert!(r.validate().is_err(), "inert kinds carry no hash");
    let mut r = rec("git/pr", &[]);
    r.params_schema = serde_json::json!({"type":"string"});
    assert!(r.validate().is_err());
    let mut r = rec("git/pr", &[]);
    r.category = "other".into();
    assert!(r.validate().is_err(), "category is segment 0");
    let mut r = rec("git/pr", &["local/git/x"]);
    assert!(r.validate().is_err(), "local deps disallowed");
    r.deps = (0..9).map(|i| format!("d/n{i}")).collect();
    assert!(r.validate().is_err(), "max 8 deps");
    let mut r = rec("git/pr", &[]);
    r.inline_payload = Some("x".repeat(6 * 1024 + 1));
    assert!(r.validate().is_err());
    // duplicate keys and unknown fields are rejected on decode
    let good = String::from_utf8(rec("git/pr", &[]).encode().unwrap()).unwrap();
    let dup = good.replacen('{', "{\"title\":\"x\",", 1);
    assert!(SkillRecord::decode(dup.as_bytes()).is_err());
    let unk = good.replacen('{', "{\"zzz\":1,", 1);
    assert!(SkillRecord::decode(unk.as_bytes()).is_err());
}

// ------------------------------------------------------------------ stores

#[test]
fn overlay_tombstone_shadows_base_and_never_unmasks() {
    let mut base = MemStore::new();
    base.put("skills/a/b.json", b"BASE").unwrap();
    base.put("skills/a/c.json", b"BASEC").unwrap();
    let mut ov = OverlayStore::new(base, MemStore::new());
    assert_eq!(
        ov.get("skills/a/b.json").unwrap().as_deref(),
        Some(&b"BASE"[..])
    );
    ov.put("skills/a/b.json", b"UP").unwrap();
    assert_eq!(
        ov.get("skills/a/b.json").unwrap().as_deref(),
        Some(&b"UP"[..])
    );
    ov.remove("skills/a/b.json").unwrap();
    assert_eq!(ov.upper.files["skills/a/b.json"], TOMBSTONE_BYTES);
    assert_eq!(
        ov.get("skills/a/b.json").unwrap(),
        None,
        "tombstone hides live base"
    );
    assert_eq!(
        ov.get_raw("skills/a/b.json").unwrap().as_deref(),
        Some(TOMBSTONE_BYTES)
    );
    // removing something only in the base also masks it
    ov.remove("skills/a/c.json").unwrap();
    assert_eq!(ov.get("skills/a/c.json").unwrap(), None);
    assert!(
        ov.base.files.contains_key("skills/a/c.json"),
        "base untouched"
    );
    // a fresh put resurrects over the tombstone
    ov.put("skills/a/c.json", b"NEW").unwrap();
    assert_eq!(
        ov.get("skills/a/c.json").unwrap().as_deref(),
        Some(&b"NEW"[..])
    );
    assert_eq!(ov.get("skills/none.json").unwrap(), None);
}

#[test]
fn engine_runs_over_overlay_and_queries_are_read_only() {
    let e = SkillsEngine::new();
    let mut base = MemStore::new();
    put(&e, &mut base, "git/pr", &[]);
    let snapshot = base.clone();
    // Pure queries over a read-only view never mutate.
    let mut ro = base.clone();
    e.summary(&mut ro).unwrap();
    e.search(
        &mut ro,
        &SearchRequest {
            query: "git".into(),
            ..Default::default()
        },
    )
    .unwrap();
    e.read(&mut ro, "git/pr").unwrap();
    e.resolve_deps(&mut ro, "git/pr").unwrap();
    assert_eq!(ro, snapshot);
    // Mutations through an overlay leave the base byte-identical.
    let mut ov = OverlayStore::new(base, MemStore::new());
    put(&e, &mut ov, "git/branch", &[]);
    assert_eq!(ov.base, snapshot);
    assert!(ov.get("skills/git/branch.json").unwrap().is_some());
    assert!(!ov.base.files.contains_key("skills/git/branch.json"));
}

// ------------------------------------------------------------------ search / read

#[test]
fn search_prefix_is_segment_aligned_local_shadows_and_no_params_schema() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    put(&e, &mut s, "git/pr/open", &[]);
    put(&e, &mut s, "github/issue", &[]);
    put(&e, &mut s, "git/branch", &[]);
    let req = |prefix: Option<&str>| SearchRequest {
        query: String::new(),
        prefix: prefix.map(str::to_owned),
        limit: 16,
        ..Default::default()
    };
    let (hits, d) = e.search(&mut s, &req(Some("git"))).unwrap();
    let names: Vec<_> = hits
        .iter()
        .map(|h| h.entry.canonical_path.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["git/branch", "git/pr/open"],
        "`git` must not match `github`"
    );
    assert_eq!(d.search_hits.len(), 2);
    let (hits, _) = e.search(&mut s, &req(Some("git/pr"))).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(e.search(&mut s, &req(Some("Bad Prefix"))).is_err());
    let json = serde_json::to_string(&hits).unwrap();
    assert!(
        !json.contains("params_schema"),
        "Tier 1 reply carries no params_schema"
    );

    // local override dedups by canonical path and shadows the base entry
    let mut local = rec("local/git/pr/open", &[]);
    local.title = "LOCAL VERSION".into();
    e.put_skill(&mut s, local, None).unwrap();
    let (hits, _) = e.search(&mut s, &req(Some("git/pr"))).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry.path, "local/git/pr/open");
    assert_eq!(hits[0].entry.title, "LOCAL VERSION");

    // miss telemetry
    let (hits, d) = e
        .search(
            &mut s,
            &SearchRequest {
                query: "zzzqqq".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(hits.is_empty());
    assert_eq!(d.miss.as_deref(), Some("zzzqqq"));
}

#[test]
fn search_takes_a_request_the_way_a_person_says_it() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    for (path, title, description) in [
        ("web/cancel", "Cancel a subscription", "End a paid plan."),
        ("web/page", "Read the page", "Say what is on the page."),
        ("web/shop", "Buy on the page", "Order from a shop page."),
        (
            "web/terms",
            "Read policies",
            "What a page asks you to accept.",
        ),
    ] {
        let mut skill = rec(path, &[]);
        skill.title = title.into();
        skill.description = description.into();
        e.put_skill(&mut s, skill, None).unwrap();
    }
    let mut first = |query: &str| {
        let req = SearchRequest {
            query: query.into(),
            limit: 4,
            ..Default::default()
        };
        let (hits, _) = e.search(&mut s, &req).unwrap();
        hits.first().map(|h| h.entry.canonical_path.clone())
    };
    // Other forms of the word, among words that say nothing.
    let found = first("could you please get my subscriptions cancelled");
    assert_eq!(found.as_deref(), Some("web/cancel"));
    // "page" is everywhere, so the rarer word decides, although "page" is in a title.
    assert_eq!(
        first("the policy on this page").as_deref(),
        Some("web/terms")
    );
    // A filler word finds a skill only when nothing better does.
    assert_eq!(first("what").as_deref(), Some("web/page"));
    assert_eq!(first("what policy").as_deref(), Some("web/terms"));
    assert_eq!(first("zzzqqq"), None);
}

#[test]
fn search_filters_scope_and_ranks_with_memcryst_weight() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    let mut a = rec("ops/alpha", &[]);
    a.scope.required_capabilities = vec!["fs.write".into()];
    a.scope.adapter_kinds = vec!["shell".into()];
    e.put_skill(&mut s, a, None).unwrap();
    let mut b = rec("ops/beta", &[]);
    b.title = "deploy things".into();
    e.put_skill(&mut s, b, None).unwrap();
    let mut c = rec("ops/gamma", &[]);
    c.title = "deploy things".into();
    c.scope.negative_exclusions = vec!["prod".into()];
    e.put_skill(&mut s, c, None).unwrap();

    let base = SearchRequest {
        query: String::new(),
        limit: 16,
        ..Default::default()
    };
    let (hits, _) = e.search(&mut s, &base).unwrap();
    let names: Vec<_> = hits
        .iter()
        .map(|h| h.entry.canonical_path.clone())
        .collect();
    assert!(
        !names.contains(&"ops/alpha".to_owned()),
        "required capability not advertised"
    );
    let with_ops = SearchRequest {
        advertised_ops: vec!["fs.write".into()],
        adapter_kind: Some("shell".into()),
        ..base.clone()
    };
    assert!(
        e.search(&mut s, &with_ops)
            .unwrap()
            .0
            .iter()
            .any(|h| h.entry.canonical_path == "ops/alpha")
    );
    let wrong_kind = SearchRequest {
        adapter_kind: Some("http".into()),
        ..with_ops.clone()
    };
    assert!(
        !e.search(&mut s, &wrong_kind)
            .unwrap()
            .0
            .iter()
            .any(|h| h.entry.canonical_path == "ops/alpha")
    );
    let excluded = SearchRequest {
        domain_tags: vec!["prod".into()],
        ..base.clone()
    };
    assert!(
        !e.search(&mut s, &excluded)
            .unwrap()
            .0
            .iter()
            .any(|h| h.entry.canonical_path == "ops/gamma")
    );

    // beta and gamma tie on relevance; successful outcomes on gamma lift it above beta.
    let q = SearchRequest {
        query: "deploy".into(),
        limit: 16,
        ..Default::default()
    };
    let (hits, _) = e.search(&mut s, &q).unwrap();
    assert_eq!(
        hits[0].entry.canonical_path, "ops/beta",
        "tie broken by path"
    );
    let mut tel = Telemetry::default();
    for i in 1..=4 {
        e.record_outcome(&mut s, &mut tel, &outcome("ops/gamma", 1, i, true))
            .unwrap();
    }
    let (hits, _) = e.search(&mut s, &q).unwrap();
    assert_eq!(
        hits[0].entry.canonical_path, "ops/gamma",
        "outcome weight reorders ties"
    );
    assert!(hits[0].score > hits[1].score);
}

#[test]
fn read_resolves_single_hop_alias_local_override_and_stats() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    put(&e, &mut s, "git/new", &[]);
    e.rename_or_merge(&mut s, "git/old", "git/new").unwrap();
    let (r, d) = e.read(&mut s, "git/old").unwrap();
    assert_eq!(r.resolved_via_alias.as_deref(), Some("git/old"));
    assert_eq!(r.record.canonical_path, "git/new");
    assert_eq!(d.reads, vec!["git/new".to_owned()]);
    assert!(r.stats.is_none());
    let mut local = rec("local/git/new", &[]);
    local.title = "MINE".into();
    e.put_skill(&mut s, local, None).unwrap();
    assert_eq!(e.read(&mut s, "git/new").unwrap().0.record.title, "MINE");
    assert_eq!(e.read(&mut s, "git/old").unwrap().0.record.title, "MINE");
    assert!(matches!(
        e.read(&mut s, "git/missing"),
        Err(EngineError::NotFound(_))
    ));
    let mut tel = Telemetry::default();
    e.record_outcome(&mut s, &mut tel, &outcome("local/git/new", 1, 1, true))
        .unwrap();
    assert_eq!(
        e.read(&mut s, "git/new")
            .unwrap()
            .0
            .stats
            .unwrap()
            .successes,
        1
    );
}

#[test]
fn aliases_compress_eagerly_and_reject_cycles() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    e.rename_or_merge(&mut s, "x/a", "x/b").unwrap();
    e.rename_or_merge(&mut s, "x/b", "x/c").unwrap();
    let r: BTreeMap<String, String> = serde_json::from_slice(&s.files[REDIRECTS_PATH]).unwrap();
    assert_eq!(r["x/a"], "x/c", "A -> B -> C compresses to A -> C");
    assert_eq!(r["x/b"], "x/c");
    // new target that itself redirects is followed eagerly
    e.rename_or_merge(&mut s, "x/d", "x/a").unwrap();
    let r: BTreeMap<String, String> = serde_json::from_slice(&s.files[REDIRECTS_PATH]).unwrap();
    assert_eq!(r["x/d"], "x/c");
    // cycle and self-loop rejection
    assert!(e.rename_or_merge(&mut s, "x/c", "x/a").is_err());
    assert!(e.rename_or_merge(&mut s, "x/c", "x/c").is_err());
    // no X -> X entries ever persisted
    let r: BTreeMap<String, String> = serde_json::from_slice(&s.files[REDIRECTS_PATH]).unwrap();
    assert!(r.iter().all(|(k, v)| k != v));
}

// ------------------------------------------------------------------ dependency graph

#[test]
fn dep_graph_depth_four_cycles_and_override_resolution() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    // chain a -> b -> c -> d -> f (depth 4) is allowed
    put(&e, &mut s, "n/f", &[]);
    put(&e, &mut s, "n/d", &["n/f"]);
    put(&e, &mut s, "n/c", &["n/d"]);
    put(&e, &mut s, "n/b", &["n/c"]);
    put(&e, &mut s, "n/a", &["n/b"]);
    let (deps, _) = e.resolve_deps(&mut s, "n/a").unwrap();
    assert_eq!(deps.deps, vec!["n/b", "n/c", "n/d", "n/f"]);
    let graph: BTreeMap<String, Vec<String>> =
        serde_json::from_slice(&s.files[DEP_GRAPH_PATH]).unwrap();
    assert_eq!(graph["n/a"], vec!["n/b".to_owned()]);
    // extending below the leaf would make depth 5 -> rejected (outgoing check)
    let mut f2 = rec("n/f", &["n/g"]);
    f2.revision = 2;
    put(&e, &mut s, "n/g", &[]);
    assert!(matches!(
        e.put_skill(&mut s, f2, Some(1)),
        Err(EngineError::DepGraph(_))
    ));
    // attaching a new parent above the root of the chain is also depth 5 (incoming check)
    let r = e.put_skill(&mut s, rec("n/top", &["n/a"]), None);
    assert!(matches!(r, Err(EngineError::DepGraph(_))), "{r:?}");
    // direct cycle: f -> a closes the loop
    let mut f3 = rec("n/f", &["n/a"]);
    f3.revision = 2;
    assert!(matches!(
        e.put_skill(&mut s, f3, Some(1)),
        Err(EngineError::DepGraph(_))
    ));
    // resolve_deps tolerates a hand-corrupted cycle (visited-set guard)
    let mut bad = MemStore::new();
    put(&e, &mut bad, "c/x", &[]);
    put(&e, &mut bad, "c/y", &["c/x"]);
    let mut x2 = rec("c/x", &["c/y"]);
    x2.revision = 2;
    bad.put("skills/c/x.json", &x2.encode().unwrap()).unwrap();
    let (d, _) = e.resolve_deps(&mut bad, "c/y").unwrap();
    assert_eq!(d.deps, vec!["c/x".to_owned()]);

    // override-resolved cycle: base x -> y is fine, but local/y -> x would close a loop via override
    let mut o = MemStore::new();
    put(&e, &mut o, "o/x", &[]);
    put(&e, &mut o, "o/y", &[]);
    put(&e, &mut o, "o/z", &["o/y"]);
    put(&e, &mut o, "o/y2", &[]);
    let _ = e.put_skill(&mut o, rec("local/o/y", &["o/z"]), None);
    assert!(
        matches!(
            e.put_skill(&mut o, rec("local/o/y", &["o/z"]), None),
            Err(EngineError::DepGraph(_)) | Err(EngineError::RevisionConflict { .. })
        ),
        "override edge y -> z with z -> y must be rejected"
    );
    assert!(
        e.effective(&mut o, "o/y").unwrap().unwrap().deps.is_empty(),
        "rejected override not live"
    );
}

#[test]
fn deprecating_local_override_revalidates_restored_base_deps() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    put(&e, &mut s, "p/a", &[]);
    put(&e, &mut s, "p/b", &["p/a"]);
    // local override of `a` drops nothing harmful; add local/b with no deps
    e.put_skill(&mut s, rec("local/p/b", &[]), None).unwrap();
    // Now make `a` depend on `b` (override-resolved b has no deps, so this is acyclic)
    let mut a2 = rec("p/a", &["p/b"]);
    a2.revision = 2;
    e.put_skill(&mut s, a2, Some(1)).unwrap();
    // Deprecating local/b would restore base b -> a, closing a -> b -> a: must be refused.
    let r = e.deprecate_skill(&mut s, "local/p/b");
    assert!(matches!(r, Err(EngineError::DepGraph(_))), "{r:?}");
    assert_eq!(
        e.effective(&mut s, "p/b").unwrap().unwrap().path,
        "local/p/b"
    );
    // A harmless deprecation succeeds and restores the base.
    let mut s2 = MemStore::new();
    put(&e, &mut s2, "q/a", &[]);
    e.put_skill(&mut s2, rec("local/q/a", &[]), None).unwrap();
    e.deprecate_skill(&mut s2, "local/q/a").unwrap();
    assert_eq!(e.effective(&mut s2, "q/a").unwrap().unwrap().path, "q/a");
}

#[test]
fn put_skill_is_optimistic_and_summary_counts_unique_active_paths() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    put(&e, &mut s, "g/a", &[]);
    assert!(matches!(
        e.put_skill(&mut s, rec("g/a", &[]), None),
        Err(EngineError::RevisionConflict { .. })
    ));
    let mut v2 = rec("g/a", &[]);
    v2.revision = 2;
    assert!(matches!(
        e.put_skill(&mut s, v2.clone(), Some(7)),
        Err(EngineError::RevisionConflict { .. })
    ));
    e.put_skill(&mut s, v2, Some(1)).unwrap();
    put(&e, &mut s, "g/b", &[]);
    e.put_skill(&mut s, rec("local/g/a", &[]), None).unwrap();
    let (sum, _) = e.summary(&mut s).unwrap();
    assert_eq!(sum.total_active, 2, "local override + base count once");
    assert_eq!(sum.categories["g"], 2);
    assert!(s.files["index/summary.json"].len() <= 1024);
    e.deprecate_skill(&mut s, "g/b").unwrap();
    assert_eq!(e.summary(&mut s).unwrap().0.total_active, 1);
}

#[test]
fn import_pack_is_atomic_and_validated() {
    for bad in ["..", "a/../b", "/x", "a//b"] {
        let refused = SkillsEngine::new().import_pack(&mut MemStore::new(), bad, vec![]);
        assert!(matches!(refused, Err(EngineError::Invalid(_))), "{bad}");
    }
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    let n = e
        .import_pack(&mut s, "core", vec![rec("k/a", &["k/b"]), rec("k/b", &[])])
        .unwrap();
    assert_eq!(n, 2);
    assert!(s.files.contains_key("packs/core.json"));
    assert_eq!(
        e.read(&mut s, "k/a").unwrap().0.record.origin,
        SkillOrigin::Pack {
            pack_id: "core".into()
        }
    );
    let before = s.clone();
    // cyclic pack writes nothing
    let r = e.import_pack(
        &mut s,
        "bad",
        vec![rec("m/a", &["m/b"]), rec("m/b", &["m/a"])],
    );
    assert!(matches!(r, Err(EngineError::DepGraph(_))));
    assert_eq!(s, before);
    assert!(
        e.import_pack(&mut s, "loc", vec![rec("local/m/a", &[])])
            .is_err()
    );
}

// ------------------------------------------------------------------ stats & health

#[test]
fn record_outcome_dedupes_rejects_stale_and_walks_health_machine() {
    let e = SkillsEngine::new();
    let mut s = MemStore::new();
    put(&e, &mut s, "h/skill", &[]);
    let mut tel = Telemetry::default();
    assert_eq!(
        e.record_outcome(&mut s, &mut tel, &outcome("h/skill", 9, 1, true))
            .unwrap(),
        OutcomeResult::StaleRevision { actual: 1 }
    );
    assert_eq!(
        e.record_outcome(&mut s, &mut tel, &outcome("h/nope", 1, 1, true))
            .unwrap(),
        OutcomeResult::UnknownSkill
    );
    assert!(matches!(
        e.record_outcome(&mut s, &mut tel, &outcome("h/skill", 1, 1, true))
            .unwrap(),
        OutcomeResult::Applied { .. }
    ));
    // same (episode, call_seq) and older are duplicates
    assert_eq!(
        e.record_outcome(&mut s, &mut tel, &outcome("h/skill", 1, 1, true))
            .unwrap(),
        OutcomeResult::Duplicate
    );
    let mut older = outcome("h/skill", 1, 1, true);
    older.episode = 0;
    assert_eq!(
        e.record_outcome(&mut s, &mut tel, &older).unwrap(),
        OutcomeResult::Duplicate
    );
    // failures: degrade at 3, quarantine at 6
    let mut healths = vec![];
    for seq in 2..=7 {
        if let OutcomeResult::Applied { health_after, .. } = e
            .record_outcome(&mut s, &mut tel, &outcome("h/skill", 1, seq, false))
            .unwrap()
        {
            healths.push(health_after);
        }
    }
    use HealthStatus::*;
    assert_eq!(
        healths,
        vec![Healthy, Healthy, Degraded, Degraded, Degraded, Quarantined]
    );
    let st = SkillStats::decode(&s.files["stats/h/skill.json"]).unwrap();
    assert!(s.files["stats/h/skill.json"].len() <= 1024);
    assert_eq!(st.failures, 6);
    assert_eq!(st.health, Quarantined);
    assert_eq!(st.last_error_kind.as_deref(), Some("boom"));
    // quarantined skills are hidden from search and read
    assert!(
        e.search(
            &mut s,
            &SearchRequest {
                limit: 16,
                ..Default::default()
            }
        )
        .unwrap()
        .0
        .is_empty()
    );
    assert!(e.read(&mut s, "h/skill").is_err());
    // recovery: successes walk Quarantined -> Degraded -> Healthy (and need a live record to count)
    let mut last = Quarantined;
    for seq in 8..20 {
        if let OutcomeResult::Applied { health_after, .. } = e
            .record_outcome(&mut s, &mut tel, &outcome("h/skill", 1, seq, true))
            .unwrap()
        {
            last = health_after;
        }
    }
    assert_eq!(last, Healthy);
    assert!(e.read(&mut s, "h/skill").is_ok());
    // stats contain no floats
    assert!(!String::from_utf8_lossy(&s.files["stats/h/skill.json"]).contains('.'));
}
