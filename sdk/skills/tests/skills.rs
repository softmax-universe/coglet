//! Phase 1a acceptance suite for `coglet-skills`.

use std::collections::BTreeMap;

use coglet_actors::{
    Actor, ActorException, AdaptedMember, AlarmKind, AlarmSeverity, CodeTreeHash, CogAddr, Coglet,
    CogletBundle, CogletGroup, CohortTag, Effects, Event, EventPayload, FactoryGateReport,
    ForkPolicy, GroupIn, GroupOut, GroupPatchEnvelope, GroupPatchPlan, ManagedCell, Manifest,
    MemberMutation, MemberWiring, MemoryWrite, OptIn, OptOut, PortSchema, ReplicaPolicy,
    SelfOptimizing, StepContext,
};
use coglet_skills::engine::{DEP_GRAPH_PATH, META_PATH, REDIRECTS_PATH, TELEMETRY_PATH};
use coglet_skills::{
    ConsolidationReason, EngineError, HealthStatus, MemStore, Outcome, OutcomeResult, OverlayStore,
    ReadOnlySkillStore, ScopeProfile, SearchRequest, SkillKind, SkillOrigin, SkillPath,
    SkillRecord, SkillStats, SkillStatus, SkillStore, SkillsCoglet, SkillsConfig, SkillsEngine,
    SkillsIn, SkillsOut, StepMeta, TOMBSTONE_BYTES, Telemetry,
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
    assert!(ov.base.files.get("skills/git/branch.json").is_none());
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
    let mut seq = 8;
    let mut last = Quarantined;
    for _ in 0..12 {
        if let OutcomeResult::Applied { health_after, .. } = e
            .record_outcome(&mut s, &mut tel, &outcome("h/skill", 1, seq, true))
            .unwrap()
        {
            last = health_after;
        }
        seq += 1;
    }
    assert_eq!(last, Healthy);
    assert!(e.read(&mut s, "h/skill").is_ok());
    // stats contain no floats
    assert!(!String::from_utf8_lossy(&s.files["stats/h/skill.json"]).contains('.'));
}

// ------------------------------------------------------------------ coglet

fn cfg() -> SkillsConfig {
    SkillsConfig::new(CogAddr::new("cog://test/skills"))
}

fn ev(step: u64, t: u64, msg: SkillsIn) -> Event<EventPayload<SkillsIn>> {
    Event::msg(format!("e{step}"), step, t, step + 100, None, msg)
}

fn step_store(
    c: &SkillsCoglet,
    s: &mut MemStore,
    evs: &[Event<EventPayload<SkillsIn>>],
) -> Effects<SkillsOut> {
    let meta = StepMeta::from_events(evs, 0);
    c.handle_with_store(evs, s, meta).unwrap()
}

/// Outputs other than the bookkeeping `TreeDelta` (meta/telemetry upserts).
fn domain_outputs(fx: &Effects<SkillsOut>) -> Vec<&SkillsOut> {
    fx.outputs
        .iter()
        .filter(|o| !matches!(o, SkillsOut::TreeDelta { .. }))
        .collect()
}

#[test]
fn coglet_holds_zero_heap_state_and_meta_lives_in_the_store() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(1, 1_000, SkillsIn::BootSync { rev: "rev1".into() })],
    );
    assert!(
        fx.outputs
            .iter()
            .any(|o| matches!(o, SkillsOut::Synced { rev } if rev == "rev1"))
    );
    let meta: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    assert_eq!(meta["last_corpus_rev"], "rev1");
    assert_eq!(meta["last_step"], 1);
    // A second, freshly built coglet sees the same persistent state (nothing lives on the value).
    let c2 = SkillsCoglet::new(cfg());
    let fx = step_store(
        &c2,
        &mut s,
        &[ev(
            2,
            2_000,
            SkillsIn::NotifyCorpusUpdated {
                rev: "rev1".into(),
                source_changed: true,
            },
        )],
    );
    assert!(domain_outputs(&fx).is_empty(), "unchanged rev is a no-op");
    let fx = step_store(
        &c2,
        &mut s,
        &[ev(
            3,
            3_000,
            SkillsIn::NotifyCorpusUpdated {
                rev: "rev2".into(),
                source_changed: true,
            },
        )],
    );
    assert!(matches!(&fx.outputs[0], SkillsOut::Synced { rev } if rev == "rev2"));
}

#[test]
fn coglet_mutation_emits_typed_tree_delta_and_never_adapter_actions() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    assert!(fx.adapter_actions.is_empty() && fx.adapter_reads.is_empty());
    assert!(matches!(&fx.outputs[0], SkillsOut::Put { revision: 1, .. }));
    let delta = fx.outputs.iter().find_map(|o| match o {
        SkillsOut::TreeDelta { upserted, removed } => Some((upserted, removed)),
        _ => None,
    });
    let (up, rm) = delta.expect("TreeDelta emitted");
    assert!(up.iter().any(|c| c.path == "skills/git/pr.json"));
    assert!(up.iter().any(|c| c.path == "index/summary.json"));
    assert!(rm.is_empty());
    // read-only queries produce no TreeDelta for the tree itself (only buffered telemetry/meta)
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            2,
            20,
            SkillsIn::Read {
                path: "git/pr".into(),
            },
        )],
    );
    let up: Vec<_> = fx
        .outputs
        .iter()
        .filter_map(|o| match o {
            SkillsOut::TreeDelta { upserted, .. } => {
                Some(upserted.iter().map(|c| c.path.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        up.iter().all(|p| p == TELEMETRY_PATH || p == META_PATH),
        "{up:?}"
    );
    // rejected mutations roll their partial writes back
    let before = s.clone();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(
            3,
            30,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    assert!(matches!(&fx.outputs[0], SkillsOut::Rejected { .. }));
    let mut after = s.clone();
    for p in [META_PATH, TELEMETRY_PATH] {
        after.files.remove(p);
    }
    let mut b = before.clone();
    for p in [META_PATH, TELEMETRY_PATH] {
        b.files.remove(p);
    }
    assert_eq!(after, b);
}

#[test]
fn telemetry_is_buffered_in_one_file_and_flushed_on_maintenance_and_outcome() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    let stats_before = s.files.keys().filter(|k| k.starts_with("stats/")).count();
    let fx = step_store(
        &c,
        &mut s,
        &[
            ev(
                2,
                20,
                SkillsIn::Read {
                    path: "git/pr".into(),
                },
            ),
            ev(
                3,
                21,
                SkillsIn::Search(SearchRequest {
                    query: "git".into(),
                    limit: 4,
                    ..Default::default()
                }),
            ),
            ev(
                4,
                22,
                SkillsIn::Search(SearchRequest {
                    query: "nothingmatches".into(),
                    limit: 4,
                    ..Default::default()
                }),
            ),
        ],
    );
    assert_eq!(
        s.files.keys().filter(|k| k.starts_with("stats/")).count(),
        stats_before,
        "no stats write on query"
    );
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert_eq!(tel.read_count["git/pr"], 1);
    assert_eq!(tel.search_hits["git/pr"], 1);
    assert_eq!(tel.query_misses["nothingmatches"], 1);
    // the maintenance timer the first step armed fires: counters flush into stats/*.json
    let timer = fx
        .timers
        .first()
        .map(|t| t.timer_id.clone())
        .or_else(|| {
            let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
            m["pending_timer"].as_str().map(str::to_owned)
        })
        .expect("timer armed");
    let fx = step_store(&c, &mut s, &[Event::timer("t1", 5, 100_000, 7, timer)]);
    let st = SkillStats::decode(&s.files["stats/git/pr.json"]).unwrap();
    assert_eq!((st.read_count, st.search_hits), (1, 1));
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert!(tel.read_count.is_empty() && tel.search_hits.is_empty());
    assert_eq!(fx.timers.len(), 1, "re-arms while work remains");
    // RecordQueryBatch folds external deltas
    step_store(
        &c,
        &mut s,
        &[ev(
            6,
            100_001,
            SkillsIn::RecordQueryBatch {
                deltas: vec![coglet_skills::QueryTelemetryDelta {
                    reads: vec!["git/pr".into()],
                    ..Default::default()
                }],
            },
        )],
    );
    let tel: Telemetry = serde_json::from_slice(&s.files[TELEMETRY_PATH]).unwrap();
    assert_eq!(tel.read_count["git/pr"], 1);
    // RecordOutcome flushes the remaining buffer for that skill
    step_store(
        &c,
        &mut s,
        &[ev(
            7,
            100_002,
            SkillsIn::RecordOutcome(outcome("git/pr", 1, 1, true)),
        )],
    );
    let st = SkillStats::decode(&s.files["stats/git/pr.json"]).unwrap();
    assert_eq!(st.read_count, 2);
    assert_eq!(st.successes, 1);
}

#[test]
fn degrade_and_quarantine_emit_alarms_and_repair_suggestions() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    let mut alarms = vec![];
    let mut repairs = 0;
    for seq in 1..=6 {
        let fx = step_store(
            &c,
            &mut s,
            &[ev(
                10 + seq,
                100 + seq,
                SkillsIn::RecordOutcome(outcome("git/pr", 1, seq, false)),
            )],
        );
        alarms.extend(fx.alarms.clone());
        repairs += fx
            .outputs
            .iter()
            .filter(|o| matches!(o, SkillsOut::RepairSuggested { .. }))
            .count();
    }
    assert_eq!(alarms.len(), 2, "{alarms:?}");
    assert_eq!(alarms[0].kind, AlarmKind::Custom("skill_degraded".into()));
    assert_eq!(alarms[0].severity, AlarmSeverity::Warning);
    assert_eq!(
        alarms[1].kind,
        AlarmKind::Custom("skill_quarantined".into())
    );
    assert_eq!(alarms[1].severity, AlarmSeverity::Critical);
    assert_eq!(repairs, 2);
}

#[test]
fn consolidation_triggers_fire_once_and_idle_ticks_do_not_churn() {
    let mut config = cfg();
    config.category_bloat_threshold = 3;
    config.co_usage_macro_threshold = 2;
    config.miss_gap_threshold = 2;
    let c = SkillsCoglet::new(config);
    let mut s = MemStore::new();
    // empty corpus: arm timer, tick, and nothing is re-armed or written beyond meta
    let fx = step_store(&c, &mut s, &[ev(1, 10, SkillsIn::Summary)]);
    let timer = fx.timers[0].timer_id.clone();
    let fx = step_store(&c, &mut s, &[Event::timer("t", 2, 100_000, 1, timer)]);
    assert!(domain_outputs(&fx).is_empty() && fx.alarms.is_empty());
    assert!(fx.timers.is_empty(), "idle: no re-arm");

    // bloat: 4 skills in one category > 3, plus near-duplicate pair
    for (i, name) in ["dup/aa", "dup/bb", "dup/cc", "dup/dd"].iter().enumerate() {
        let mut r = rec(name, &[]);
        r.title = "Alpha beta gamma delta epsilon".into();
        r.description = "alpha beta gamma delta epsilon zeta".into();
        step_store(
            &c,
            &mut s,
            &[ev(
                10 + i as u64,
                200 + i as u64,
                SkillsIn::PutSkill {
                    record: r,
                    expected_revision: None,
                },
            )],
        );
    }
    // co-usage macro + gaps through query traffic
    for i in 0..2 {
        step_store(
            &c,
            &mut s,
            &[ev(
                30 + i,
                300 + i,
                SkillsIn::RecordQueryBatch {
                    deltas: vec![coglet_skills::QueryTelemetryDelta {
                        reads: vec!["dup/aa".into(), "dup/bb".into()],
                        miss: Some("no such thing".into()),
                        ..Default::default()
                    }],
                },
            )],
        );
    }
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(&c, &mut s, &[Event::timer("t2", 40, 400_000, 2, timer)]);
    let kinds: Vec<_> = fx
        .outputs
        .iter()
        .filter_map(|o| match o {
            SkillsOut::ConsolidationProposed { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect();
    assert!(kinds.contains(&ConsolidationReason::CategoryBloat));
    assert!(kinds.contains(&ConsolidationReason::DuplicateOverlap));
    assert!(kinds.contains(&ConsolidationReason::CoUsageMacro));
    assert!(
        fx.outputs
            .iter()
            .any(|o| matches!(o, SkillsOut::GapDetected { misses: 2, .. }))
    );
    // next tick: already reported -> no repeat proposals (zero churn)
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(&c, &mut s, &[Event::timer("t3", 41, 500_000, 3, timer)]);
    assert!(!fx.outputs.iter().any(|o| matches!(
        o,
        SkillsOut::ConsolidationProposed { .. } | SkillsOut::GapDetected { .. }
    )));
    // a stale/unknown timer id is ignored entirely
    let fx = step_store(&c, &mut s, &[Event::timer("t4", 42, 600_000, 4, "bogus")]);
    assert!(domain_outputs(&fx).is_empty() && fx.timers.is_empty());
}

#[test]
fn message_plane_tick_and_llm_reply_are_handled_like_native_events() {
    let c = SkillsCoglet::new(cfg());
    let mut s = MemStore::new();
    step_store(
        &c,
        &mut s,
        &[ev(
            1,
            10,
            SkillsIn::PutSkill {
                record: rec("git/pr", &[]),
                expected_revision: None,
            },
        )],
    );
    step_store(
        &c,
        &mut s,
        &[ev(
            2,
            20,
            SkillsIn::Read {
                path: "git/pr".into(),
            },
        )],
    );
    let m: serde_json::Value = serde_json::from_slice(&s.files[META_PATH]).unwrap();
    let timer = m["pending_timer"].as_str().unwrap().to_owned();
    let fx = step_store(
        &c,
        &mut s,
        &[ev(3, 90_000, SkillsIn::MaintenanceTick { timer_id: timer })],
    );
    assert!(
        s.files.contains_key("stats/git/pr.json"),
        "message-plane tick flushes telemetry"
    );
    assert_eq!(fx.timers.len(), 1);
    let reply = SkillsIn::LlmCompleted {
        request_id: "r".into(),
        correlation_id: "c".into(),
        reply: Err(coglet_actors::actor::LlmError {
            code: "x".into(),
            message: "y".into(),
            retryable: false,
        }),
    };
    assert!(
        step_store(&c, &mut s, &[ev(4, 90_001, reply)])
            .alarms
            .is_empty()
    );
    let native = Event {
        event_id: "n".into(),
        step: 5,
        logical_time: 90_002,
        seed: 1,
        sender: None,
        payload: EventPayload::LlmReply {
            request_id: "r".into(),
            correlation_id: "c".into(),
            reply: Err(coglet_actors::actor::LlmError {
                code: "x".into(),
                message: "y".into(),
                retryable: false,
            }),
        },
    };
    assert!(step_store(&c, &mut s, &[native]).alarms.is_empty());
}

// ------------------------------------------------------------------ actor / cell / group / optimizing

/// An actor that mutates skills and then raises, to prove `/data` rollback.
#[derive(Clone)]
struct Tripwire {
    inner: SkillsCoglet,
}

impl Actor for Tripwire {
    type In = SkillsIn;
    type Out = SkillsOut;
    fn handle(
        &mut self,
        events: &[Event<EventPayload<SkillsIn>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<SkillsOut>, ActorException> {
        let fx = self.inner.handle(events, ctx)?;
        if events.iter().any(|e| e.event_id == "boom") {
            return Err(ActorException {
                kind: coglet_actors::ExceptionKind::InvariantViolation,
                message: "boom after mutation".into(),
                retryable: false,
            });
        }
        Ok(fx)
    }
}

fn hash(tag: &str) -> CodeTreeHash {
    CodeTreeHash::from_bytes_sha256(tag.as_bytes())
}

#[test]
fn managed_cell_rolls_back_skill_state_on_actor_exception() {
    let mut cell = ManagedCell::new(
        CogAddr::new("cog://test/skills"),
        Manifest::minimal("skills"),
        hash("r0"),
        Tripwire {
            inner: SkillsCoglet::new(cfg()),
        },
    );
    cell.step(&[ev(
        1,
        10,
        SkillsIn::PutSkill {
            record: rec("git/pr", &[]),
            expected_revision: None,
        },
    )])
    .unwrap();
    assert!(cell.read_data("skills/git/pr.json").is_some());
    let snapshot_meta = cell.read_data(META_PATH).map(<[u8]>::to_vec);
    let mut boom = ev(
        2,
        20,
        SkillsIn::PutSkill {
            record: rec("git/branch", &[]),
            expected_revision: None,
        },
    );
    boom.event_id = "boom".into();
    assert!(cell.step(&[boom]).is_err());
    assert!(
        cell.read_data("skills/git/branch.json").is_none(),
        "mutation rolled back"
    );
    assert_eq!(cell.read_data(META_PATH).map(<[u8]>::to_vec), snapshot_meta);
    assert!(
        cell.read_data("skills/git/pr.json").is_some(),
        "prior committed state kept"
    );
    // Actor impl works directly against StepContext as well.
    let mut ctx = StepContext::new(CogAddr::new("cog://x"), 0, 5, 1, BTreeMap::new());
    let mut actor = SkillsCoglet::new(cfg());
    let fx = actor
        .handle(
            &[ev(
                1,
                5,
                SkillsIn::PutSkill {
                    record: rec("a/b", &[]),
                    expected_revision: None,
                },
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(fx.outputs[0], SkillsOut::Put { .. }));
    assert!(ctx.read_data("skills/a/b.json").is_some());
}

fn group_with_skills() -> CogletGroup<SkillsIn, SkillsOut> {
    let r0 = hash("g0");
    let mut group = CogletGroup::<SkillsIn, SkillsOut>::new(
        CogAddr::new("cog://test/group"),
        Manifest::minimal("group"),
        r0.clone(),
    );
    let schema = PortSchema {
        in_schema: "SkillsIn".into(),
        out_schema: "SkillsOut".into(),
    };
    group.insert_member(
        "skills",
        CogletBundle {
            code_rev: r0.clone(),
            manifest: Manifest::minimal("skills"),
            port_schema: schema,
        },
        ReplicaPolicy::Singleton,
        ForkPolicy::CoWForkable,
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://test/group/skills"),
                Manifest::minimal("skills"),
                r0,
                SkillsCoglet::new(cfg()),
            ),
            |m: &SkillsIn| Some(m.clone()),
            |o| o,
        )),
    );
    group
}

#[test]
fn coglet_group_delivers_maintenance_tick_and_llm_completed_on_the_message_plane() {
    let mut group = group_with_skills();
    let send = |g: &mut CogletGroup<SkillsIn, SkillsOut>, step: u64, t: u64, msg: SkillsIn| {
        g.step(&[Event::msg(
            format!("g{step}"),
            step,
            t,
            step,
            None,
            GroupIn::Targeted {
                member_id: "skills".into(),
                slot_id: None,
                msg,
            },
        )])
        .unwrap()
    };
    send(
        &mut group,
        0,
        10,
        SkillsIn::PutSkill {
            record: rec("git/pr", &[]),
            expected_revision: None,
        },
    );
    let fx = send(
        &mut group,
        1,
        20,
        SkillsIn::Read {
            path: "git/pr".into(),
        },
    );
    // the member armed a timer through its own effects; discover its id from the first step's timers
    assert!(fx.outputs.iter().any(|o| matches!(
        o,
        GroupOut::Domain {
            out: SkillsOut::Read(_),
            ..
        }
    )));
    let first = send(&mut group, 2, 30, SkillsIn::Summary);
    let _ = first;
    // a MaintenanceTick with an unknown id is a harmless no-op through the group
    let fx = send(
        &mut group,
        3,
        40,
        SkillsIn::MaintenanceTick {
            timer_id: "unknown".into(),
        },
    );
    assert!(fx.alarms.is_empty());
    let fx = send(
        &mut group,
        4,
        50,
        SkillsIn::LlmCompleted {
            request_id: "r".into(),
            correlation_id: "c".into(),
            reply: Err(coglet_actors::actor::LlmError {
                code: "x".into(),
                message: "m".into(),
                retryable: false,
            }),
        },
    );
    assert!(
        fx.outputs
            .iter()
            .all(|o| !matches!(o, GroupOut::MemberFaulted { .. }))
    );
}

#[test]
fn self_optimizing_canary_isolates_cow_fork_and_tags_tree_deltas_by_cohort() {
    let group = group_with_skills();
    let mut opt: SelfOptimizing<CogletGroup<SkillsIn, SkillsOut>, String> =
        SelfOptimizing::for_group(
            CogAddr::new("cog://test/self_opt"),
            group,
            |w: MemoryWrite| SkillsIn::BootSync { rev: w.record },
        );
    let msg = |m: SkillsIn| GroupIn::Targeted {
        member_id: "skills".into(),
        slot_id: None,
        msg: m,
    };
    // seed the LKG tree
    let seed = opt
        .step(&[Event::msg(
            "s0",
            0,
            10,
            1,
            None,
            OptIn::Domain {
                variant: None,
                msg: msg(SkillsIn::PutSkill {
                    record: rec("git/pr", &[]),
                    expected_revision: None,
                }),
            },
        )])
        .unwrap();
    assert!(seed.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(_),
            ..
        }
    )));

    let r1 = hash("g1");
    let schema = PortSchema {
        in_schema: "SkillsIn".into(),
        out_schema: "SkillsOut".into(),
    };
    let plan = GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
        generation: 1,
        candidate_group_rev: r1.clone(),
        mutations: vec![MemberMutation::AddMember {
            member_id: "extra".into(),
            bundle: CogletBundle {
                code_rev: r1,
                manifest: Manifest::minimal("extra"),
                port_schema: schema,
            },
            replicas: ReplicaPolicy::Singleton,
            fork_policy: ForkPolicy::CoWForkable,
            wiring: MemberWiring::default(),
        }],
        updated_routes: BTreeMap::new(),
    });
    opt.start_group_canary(
        1,
        plan,
        &FactoryGateReport {
            candidate_id: "c".into(),
            build_passed: true,
            journal_replay_passed: true,
            cache_hit_preserved: true,
        },
        None,
    )
    .unwrap();

    // a canary-tagged mutation lands only in the CoW fork
    let out = opt
        .step(&[Event::msg(
            "c1",
            1,
            20,
            2,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::PutSkill {
                    record: rec("canary/only", &[]),
                    expected_revision: None,
                }),
            },
        )])
        .unwrap();
    let delta_paths = |tag_is_canary: bool| -> Vec<String> {
        out.outputs
            .iter()
            .filter_map(|o| match o {
                OptOut::Domain {
                    variant_tag,
                    out:
                        GroupOut::Domain {
                            out: SkillsOut::TreeDelta { upserted, .. },
                            ..
                        },
                } if matches!(variant_tag, CohortTag::Canary(_)) == tag_is_canary => {
                    Some(upserted.iter().map(|c| c.path.clone()).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect()
    };
    assert!(
        delta_paths(true).contains(&"skills/canary/only.json".to_owned()),
        "canary TreeDelta tagged Canary"
    );
    assert!(
        delta_paths(false).is_empty(),
        "nothing leaks into the LKG cohort"
    );

    // LKG reads do not see the canary-only skill
    let lkg = opt
        .step(&[Event::msg(
            "l1",
            2,
            30,
            3,
            None,
            OptIn::Domain {
                variant: None,
                msg: msg(SkillsIn::Read {
                    path: "canary/only".into(),
                }),
            },
        )])
        .unwrap();
    assert!(lkg.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(_),
            out: GroupOut::Domain {
                out: SkillsOut::Rejected { .. },
                ..
            }
        }
    )));
    // while the canary does
    let can = opt
        .step(&[Event::msg(
            "c2",
            3,
            40,
            4,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::Read {
                    path: "canary/only".into(),
                }),
            },
        )])
        .unwrap();
    assert!(can.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Canary(1),
            out: GroupOut::Domain {
                out: SkillsOut::Read(_),
                ..
            }
        }
    )));
    // and the CoW fork inherited the LKG tree
    let can = opt
        .step(&[Event::msg(
            "c3",
            4,
            50,
            5,
            None,
            OptIn::Domain {
                variant: Some(CohortTag::Canary(1)),
                msg: msg(SkillsIn::Read {
                    path: "git/pr".into(),
                }),
            },
        )])
        .unwrap();
    assert!(can.outputs.iter().any(|o| matches!(
        o,
        OptOut::Domain {
            variant_tag: CohortTag::Canary(1),
            out: GroupOut::Domain {
                out: SkillsOut::Read(_),
                ..
            }
        }
    )));
}

#[test]
fn crate_has_no_forbidden_dependencies() {
    let manifest = include_str!("../Cargo.toml");
    for banned in [
        "rusqlite",
        "coglet-db",
        "coglet-hub",
        "coglet-llm",
        "tokio",
        "reqwest",
        "chrono",
    ] {
        assert!(
            !manifest.contains(banned),
            "{banned} must not be a dependency"
        );
    }
    let _ = ActorException {
        kind: coglet_actors::ExceptionKind::CorruptState,
        message: String::new(),
        retryable: false,
    };
    let _: Option<&dyn ReadOnlySkillStore> = None;
    let _ = SkillStatus::Active;
}
