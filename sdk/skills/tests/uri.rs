//! Skill URI grammar, dispatch and coglet wiring.

use coglet_actors::{CogAddr, Event, EventPayload};
use coglet_skills::engine::{REDIRECTS_PATH, TELEMETRY_PATH};
use coglet_skills::{
    CallerScope, EngineError, HealthStatus, MemStore, NodeCommand, NodeHelp, NodePath, Outcome,
    OutcomeResult, ReadOnlySkillStore, ScopeProfile, SkillKind, SkillOrigin, SkillPath,
    SkillRecord, SkillStats, SkillStatus, SkillStore, SkillUri, SkillsCoglet, SkillsConfig,
    SkillsEngine, SkillsIn, SkillsOut, StepMeta, Telemetry, UriError, UriReply,
};

fn rec(path: &str, kind: SkillKind) -> SkillRecord {
    let sp = SkillPath::parse(path).unwrap();
    let script = kind == SkillKind::Script;
    SkillRecord {
        path: path.to_owned(),
        canonical_path: sp.canonical_path().to_owned(),
        category: sp.category().to_owned(),
        title: format!("Title {}", sp.canonical_path().replace('/', " ")),
        description: format!("does {path} things"),
        tags: vec![],
        kind,
        params_schema: serde_json::json!({"type":"object","properties":{}}),
        scope: ScopeProfile::default(),
        optional_ops: vec![],
        deps: vec![],
        origin: SkillOrigin::Local,
        status: SkillStatus::Active,
        revision: 1,
        code_sha256: script.then(|| format!("sha256:{}", "a".repeat(64))),
        runtime_target: None,
        inline_payload: (!script).then(|| "payload".into()),
    }
}

fn put(s: &mut MemStore, record: SkillRecord) {
    SkillsEngine::new().put_skill(s, record, None).unwrap();
}

fn store(records: &[(&str, SkillKind)]) -> MemStore {
    let mut s = MemStore::new();
    for (path, kind) in records {
        put(&mut s, rec(path, *kind));
    }
    s
}

fn dispatch(s: &mut MemStore, raw: &str) -> Result<UriReply, EngineError> {
    SkillsEngine::new()
        .dispatch_uri(s, raw, None, 0)
        .map(|(r, _)| r)
}

fn invalid(r: Result<UriReply, EngineError>, needle: &str) {
    match r {
        Err(EngineError::Invalid(m)) => assert!(m.contains(needle), "{m}"),
        other => panic!("expected Invalid({needle}), got {other:?}"),
    }
}

fn read_path(r: Result<UriReply, EngineError>) -> String {
    match r {
        Ok(UriReply::Read(r)) => r.record.path,
        other => panic!("expected Read, got {other:?}"),
    }
}

// ------------------------------------------------------------------ grammar

#[test]
fn sigils_aliases_and_display_round_trip() {
    let cmd = |raw: &str| SkillUri::parse(raw).unwrap().command;
    assert_eq!(cmd("/git#!"), NodeCommand::Run(String::new()));
    assert_eq!(cmd("/git#~open pr"), NodeCommand::Match("open pr".into()));
    assert_eq!(cmd("/git#?"), NodeCommand::Help(String::new()));
    assert_eq!(cmd("/git#/"), NodeCommand::Base(String::new()));
    assert_eq!(cmd("/git"), NodeCommand::Base(String::new()));
    assert_eq!(cmd("/git#/?v"), NodeCommand::Base("v".into()));
    for (alias, sigil) in [
        (
            "/git#skill:///sys/run?{\"a\": \"b c\"}",
            "/git#!{\"a\": \"b c\"}",
        ),
        ("/git#skill:///sys/match?open pr", "/git#~open pr"),
        ("/git#skill:///sys/base", "/git#/"),
        ("/git#skill:///sys/help", "/git#?"),
        (
            "/git#skill:///sys/run?{\"title\":\"fix #12\"}",
            "/git#!{\"title\":\"fix #12\"}",
        ),
        ("/git#skill:///sys/match?fix #12", "/git#~fix #12"),
        ("/git#skill:///sys/base?a#b", "/git#/?a#b"),
        ("/git#skill:///sys/help?a#b", "/git#?a#b"),
    ] {
        assert_eq!(SkillUri::parse(alias), SkillUri::parse(sigil), "{alias}");
    }
    for raw in [
        "/#/",
        "/local/git/pr/open#!{}",
        "/git/pr#~??x",
        "/git#/local/tools/fmt/check?x=1",
        "/git#https://example.com/a?b=%20",
    ] {
        let parsed = SkillUri::parse(raw).unwrap();
        assert_eq!(SkillUri::parse(&parsed.to_string()).unwrap(), parsed);
    }
    for raw in ["/git#/tools/fmt", "/git#skill:///tools/fmt"] {
        match cmd(raw) {
            NodeCommand::Skill { path, query: None } => assert_eq!(path.full(), "tools/fmt"),
            other => panic!("{raw}: {other:?}"),
        }
    }
    match cmd("/git#/local/tools/fmt/check") {
        NodeCommand::Skill { path, .. } => assert_eq!(path.full(), "local/tools/fmt/check"),
        other => panic!("{other:?}"),
    }
    assert_eq!(NodePath::parse("/"), Ok(NodePath::Root));
}

#[test]
fn malformed_uris_fail_closed() {
    let err = |raw: &str| SkillUri::parse(raw).unwrap_err();
    assert_eq!(err("/git#"), UriError::EmptyFragment);
    assert_eq!(err("/git#/a/b#c"), UriError::NestedFragment);
    assert_eq!(err("/git#x://a#c"), UriError::NestedFragment);
    assert_eq!(err("/git#x://a?q=#c"), UriError::NestedFragment);
    assert_eq!(err("/git#/tools/fmt?#c"), UriError::NestedFragment);
    assert_eq!(err("/git#skill:///sys/run#c"), UriError::NestedFragment);
    assert_eq!(err("/git#~a\nb"), UriError::ControlChar);
    assert_eq!(err("/git#~a\u{85}b"), UriError::ControlChar);
    assert_eq!(
        err(&format!("/git#~{}", "a".repeat(1024))),
        UriError::TooLong
    );
    for raw in [
        "",
        "git#?",
        "/git/",
        "/local#?",
        "/local/git#?",
        "/local/local/x#?",
        "/a/b/c/d",
        "/git/..#?",
        "/Git",
    ] {
        assert!(matches!(err(raw), UriError::InvalidPath(_)), "{raw}");
    }
    for raw in [
        "/git#nope",
        "/git#/tools",
        "/git#/tools/../x",
        "/git#skill://host/x",
        "/git#skill:x",
        "/git#HTTP://x",
        "/git#https://",
        "/git#https://?q",
        "/git#https://a b",
        "/git#https://a/../b",
        "/git#https://a/%2E%2e/b",
        "/git#https://a/%zz",
    ] {
        assert!(matches!(err(raw), UriError::InvalidCommand(_)), "{raw}");
    }
}

// ------------------------------------------------------------------ resolution

#[test]
fn two_segment_nodes_resolve_as_leaf_or_subtree() {
    let mut s = store(&[
        ("git/pr/open", SkillKind::Recipe),
        ("local/git/sync", SkillKind::Recipe),
    ]);
    assert!(matches!(dispatch(&mut s, "/"), Ok(UriReply::Summary(_))));
    for node in ["/git", "/git/pr"] {
        match dispatch(&mut s, node) {
            Ok(UriReply::Browse { hits, .. }) => assert!(!hits.is_empty(), "{node}"),
            other => panic!("{node}: {other:?}"),
        }
    }
    // A `local/`-only leaf is not a subtree; its canonical base address does not exist.
    assert!(matches!(
        dispatch(&mut s, "/git/sync"),
        Err(EngineError::NotFound(_))
    ));
    assert_eq!(
        read_path(dispatch(&mut s, "/local/git/sync")),
        "local/git/sync"
    );
    // An alias makes the path a leaf even though nothing is stored under its own name.
    s.put(REDIRECTS_PATH, br#"{"git/old":"git/pr/open"}"#)
        .unwrap();
    assert_eq!(read_path(dispatch(&mut s, "/git/old")), "git/pr/open");
}

#[test]
fn base_reads_ignore_overrides_and_local_reads_never_fall_back() {
    let mut s = store(&[
        ("git/pr", SkillKind::Recipe),
        ("local/git/pr", SkillKind::Recipe),
        ("git/sync", SkillKind::Recipe),
    ]);
    assert_eq!(read_path(dispatch(&mut s, "/git/pr#/")), "git/pr");
    assert_eq!(read_path(dispatch(&mut s, "/local/git/pr")), "local/git/pr");
    assert!(matches!(
        dispatch(&mut s, "/local/git/sync"),
        Err(EngineError::NotFound(_))
    ));
}

#[test]
fn help_is_progressive_and_match_is_scoped_to_the_node() {
    let mut s = store(&[
        ("git/pr/open", SkillKind::Script),
        ("git/sync", SkillKind::Recipe),
        ("web/open", SkillKind::Recipe),
    ]);
    match dispatch(&mut s, "/git#?") {
        Ok(UriReply::Help(h)) => match *h {
            NodeHelp::Tree {
                skills,
                subtrees,
                children,
                ..
            } => {
                assert_eq!((skills, subtrees), (2, 1));
                let nodes: Vec<_> = children.iter().map(|c| c.node.as_str()).collect();
                assert_eq!(nodes, ["/git/pr", "/git/sync"]);
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    match dispatch(&mut s, "/git/pr/open#?") {
        Ok(UriReply::Help(h)) => match *h {
            NodeHelp::Leaf {
                revision,
                health,
                commands,
                ..
            } => {
                assert_eq!((revision, health), (1, HealthStatus::Healthy));
                assert_eq!(commands, ["#!", "#~", "#/", "#?"]);
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    match dispatch(&mut s, "/git#~open") {
        Ok(UriReply::Match(hits)) => {
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].entry.path, "git/pr/open");
        }
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------------------ run

#[test]
fn run_plan_revision_round_trips_into_record_outcome() {
    let mut s = store(&[("git/pr", SkillKind::Script)]);
    let Ok(UriReply::RunPlan(plan)) = dispatch(&mut s, "/git/pr#!{\"n\":1}") else {
        panic!("expected a run plan");
    };
    assert_eq!(plan.params, serde_json::json!({"n":1}));
    let outcome = Outcome {
        path: plan.resolved_from,
        revision: plan.revision,
        episode: 1,
        call_seq: 1,
        success: true,
        aborted: false,
        score_permille: 500,
        duration_ms: 1,
        error_kind: None,
        step: 1,
    };
    let result = SkillsEngine::new()
        .record_outcome(&mut s, &mut Telemetry::default(), &outcome)
        .unwrap();
    assert!(matches!(result, OutcomeResult::Applied { .. }));
}

#[test]
fn run_rejects_inert_nodes_trees_and_bad_arguments() {
    let mut s = store(&[
        ("git/pr", SkillKind::Script),
        ("git/note", SkillKind::Recipe),
    ]);
    for raw in ["/#!", "/git#!", "/git/note#!"] {
        invalid(dispatch(&mut s, raw), "node not runnable");
    }
    invalid(
        dispatch(&mut s, "/git/pr#!{\"a\":1,\"a\":2}"),
        "run arguments",
    );
    invalid(dispatch(&mut s, "/git/pr#![1]"), "JSON object");
}

#[test]
fn stale_quarantined_stats_do_not_lock_out_a_repaired_skill() {
    let mut s = store(&[("git/pr", SkillKind::Script)]);
    let mut stats = SkillStats::new("git/pr", 1);
    stats.health = HealthStatus::Quarantined;
    s.put("stats/git/pr.json", &stats.encode().unwrap())
        .unwrap();
    invalid(dispatch(&mut s, "/git/pr#!"), "quarantined");
    let mut repaired = rec("git/pr", SkillKind::Script);
    repaired.revision = 2;
    SkillsEngine::new()
        .put_skill(&mut s, repaired, Some(1))
        .unwrap();
    assert!(matches!(
        dispatch(&mut s, "/git/pr#!"),
        Ok(UriReply::RunPlan(p)) if p.revision == 2
    ));
}

#[test]
fn quarantined_override_never_falls_back_to_the_base_on_run() {
    let mut s = store(&[("git/pr", SkillKind::Script)]);
    let mut local = rec("local/git/pr", SkillKind::Script);
    local.status = SkillStatus::Quarantined;
    put(&mut s, local);
    invalid(dispatch(&mut s, "/git/pr#!"), "quarantined");
    invalid(dispatch(&mut s, "/local/git/pr#!"), "quarantined");
}

#[test]
fn caller_scope_is_fail_closed() {
    let mut s = MemStore::new();
    let mut r = rec("git/pr", SkillKind::Script);
    r.scope = ScopeProfile {
        adapter_kinds: vec!["cli".into()],
        required_capabilities: vec!["net".into()],
        domain_tags: vec!["code".into()],
        negative_exclusions: vec!["prod".into()],
    };
    put(&mut s, r);
    let full = CallerScope {
        adapter_kind: Some("cli".into()),
        advertised_ops: vec!["net".into()],
        domain_tags: vec!["code".into()],
    };
    let mut run = |scope: Option<&CallerScope>| {
        SkillsEngine::new()
            .dispatch_uri(&mut s, "/git/pr#!", scope, 0)
            .map(|(r, _)| r)
    };
    assert!(matches!(run(Some(&full)), Ok(UriReply::RunPlan(_))));
    invalid(run(None), "caller scope");
    let mut no_adapter = full.clone();
    no_adapter.adapter_kind = None;
    let mut no_cap = full.clone();
    no_cap.advertised_ops.clear();
    let mut no_tag = full.clone();
    no_tag.domain_tags.clear();
    let mut excluded = full.clone();
    excluded.domain_tags.push("prod".into());
    for scope in [no_adapter, no_cap, no_tag, excluded] {
        invalid(run(Some(&scope)), "caller scope");
    }
}

// ------------------------------------------------------------------ delegation

#[test]
fn delegated_commands_attach_the_skill_and_respect_the_hop_limit() {
    let mut s = store(&[
        ("tools/fmt", SkillKind::Script),
        ("local/tools/fmt/check", SkillKind::Recipe),
    ]);
    let e = SkillsEngine::new();
    for (raw, path) in [
        ("/git#/tools/fmt?x", "tools/fmt"),
        (
            "/git#skill:///local/tools/fmt/check",
            "local/tools/fmt/check",
        ),
    ] {
        match e.dispatch_uri(&mut s, raw, None, 1).unwrap().0 {
            UriReply::Delegated(d) => {
                assert_eq!(d.hop, 2);
                assert_eq!(d.command_skill.unwrap().record.path, path);
            }
            other => panic!("{other:?}"),
        }
    }
    match dispatch(&mut s, "/git#mcp+x://server/tool?a=1") {
        Ok(UriReply::Delegated(d)) => {
            assert_eq!(d.command, "mcp+x://server/tool");
            assert_eq!(d.query.as_deref(), Some("a=1"));
            assert!(d.command_skill.is_none());
        }
        other => panic!("{other:?}"),
    }
    for (raw, hop) in [("/git#/tools/fmt", 2), ("/git#x://y", 2), ("/#/", 3)] {
        let r = e.dispatch_uri(&mut s, raw, None, hop).map(|(r, _)| r);
        invalid(r, "hop limit");
    }
    assert!(matches!(
        dispatch(&mut s, "/git#/tools/missing"),
        Err(EngineError::NotFound(_))
    ));
}

// ------------------------------------------------------------------ gates and subtrees

fn quarantine_stats(s: &mut MemStore, path: &str) {
    let mut stats = SkillStats::new(path, 1);
    stats.health = HealthStatus::Quarantined;
    s.put(&format!("stats/{path}.json"), &stats.encode().unwrap())
        .unwrap();
}

#[test]
fn delegation_passes_the_same_gate_as_run() {
    let base = [("tools/fmt", SkillKind::Script)];
    let raw = "/git#/tools/fmt";

    let mut s = store(&base);
    let mut local = rec("local/tools/fmt", SkillKind::Script);
    local.status = SkillStatus::Quarantined;
    put(&mut s, local);
    invalid(dispatch(&mut s, raw), "quarantined");

    let mut s = store(&base);
    quarantine_stats(&mut s, "tools/fmt");
    invalid(dispatch(&mut s, raw), "quarantined");

    let mut s = MemStore::new();
    let mut scoped = rec("tools/fmt", SkillKind::Script);
    scoped.scope.required_capabilities = vec!["net".into()];
    put(&mut s, scoped);
    invalid(dispatch(&mut s, raw), "caller scope");
}

#[test]
fn dependencies_are_gated_without_falling_back() {
    let with_dep = |dep: SkillRecord| {
        let mut s = MemStore::new();
        put(&mut s, dep);
        let mut root = rec("git/pr", SkillKind::Script);
        root.deps = vec!["tools/fmt".into()];
        put(&mut s, root);
        s
    };
    let dep = || rec("tools/fmt", SkillKind::Script);
    let raws = ["/git/pr#!", "/git#/git/pr"];

    let mut overridden = with_dep(dep());
    let mut local = rec("local/tools/fmt", SkillKind::Script);
    local.status = SkillStatus::Quarantined;
    put(&mut overridden, local);
    let mut by_stats = with_dep(dep());
    quarantine_stats(&mut by_stats, "tools/fmt");
    let mut scoped_dep = dep();
    scoped_dep.scope.required_capabilities = vec!["net".into()];
    let mut scoped = with_dep(scoped_dep);
    for raw in raws {
        invalid(dispatch(&mut overridden, raw), "quarantined");
        invalid(dispatch(&mut by_stats, raw), "quarantined");
        invalid(dispatch(&mut scoped, raw), "caller scope");
    }
}

#[test]
fn help_reports_the_quarantined_record_run_would_act_on() {
    let mut s = store(&[("git/pr", SkillKind::Script)]);
    quarantine_stats(&mut s, "git/pr");
    let mut only_local = MemStore::new();
    let mut local = rec("local/git/pr", SkillKind::Script);
    local.status = SkillStatus::Quarantined;
    put(&mut only_local, local.clone());
    let mut overridden = store(&[("git/pr", SkillKind::Script)]);
    put(&mut overridden, local);
    for s in [&mut s, &mut only_local, &mut overridden] {
        let Ok(UriReply::Help(help)) = dispatch(s, "/git/pr#?") else {
            panic!("expected help");
        };
        let NodeHelp::Leaf {
            health, commands, ..
        } = *help
        else {
            panic!("expected a leaf");
        };
        assert_eq!(health, HealthStatus::Quarantined);
        assert_eq!(commands, ["#~", "#/", "#?"]);
    }
}

#[test]
fn a_deprecated_leaf_stays_a_leaf_and_match_still_searches_below_it() {
    let mut s = store(&[
        ("git/pr", SkillKind::Recipe),
        ("git/pr/open", SkillKind::Recipe),
    ]);
    SkillsEngine::new()
        .deprecate_skill(&mut s, "git/pr")
        .unwrap();
    for raw in ["/git/pr", "/git/pr#?"] {
        assert!(
            matches!(dispatch(&mut s, raw), Err(EngineError::NotFound(_))),
            "{raw}"
        );
    }
    match dispatch(&mut s, "/git/pr#~") {
        Ok(UriReply::Match(hits)) => assert_eq!(hits[0].entry.path, "git/pr/open"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_local_only_record_hides_the_base_subtree_from_base_reads() {
    let mut s = store(&[
        ("local/git/pr", SkillKind::Recipe),
        ("git/pr/open", SkillKind::Recipe),
    ]);
    assert!(matches!(
        dispatch(&mut s, "/git/pr#/"),
        Err(EngineError::NotFound(_))
    ));
    match dispatch(&mut s, "/git/pr#~") {
        Ok(UriReply::Match(hits)) => {
            assert!(hits.iter().any(|h| h.entry.path == "git/pr/open"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn local_subtrees_list_overrides_only() {
    let mut s = store(&[
        ("local/git/pr/open", SkillKind::Recipe),
        ("git/pr/close", SkillKind::Recipe),
    ]);
    for raw in ["/local/git/pr", "/local/git/pr#~", "/local/git/pr#~things"] {
        let hits = match dispatch(&mut s, raw) {
            Ok(UriReply::Browse { hits, .. } | UriReply::Match(hits)) => hits,
            other => panic!("{raw}: {other:?}"),
        };
        let paths: Vec<_> = hits.iter().map(|h| h.entry.path.as_str()).collect();
        assert_eq!(paths, ["local/git/pr/open"], "{raw}");
    }
    let Ok(UriReply::Help(help)) = dispatch(&mut s, "/local/git/pr#?") else {
        panic!("expected help");
    };
    let NodeHelp::Tree {
        skills, children, ..
    } = *help
    else {
        panic!("expected a tree");
    };
    assert_eq!(skills, 1);
    assert_eq!(children[0].node, "/local/git/pr/open");
    match dispatch(&mut s, "/local/git/pr/close#~") {
        Ok(UriReply::Match(hits)) => assert!(hits.is_empty()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn browsing_reports_truncation_and_records_no_search_hits() {
    let mut s = MemStore::new();
    for i in 0..18 {
        put(&mut s, rec(&format!("git/s{i:02}"), SkillKind::Recipe));
    }
    let (reply, delta) = SkillsEngine::new()
        .dispatch_uri(&mut s, "/git", None, 0)
        .unwrap();
    let UriReply::Browse { hits, total } = reply else {
        panic!("expected browse");
    };
    assert_eq!((hits.len(), total), (16, 18));
    assert!(delta.search_hits.is_empty() && delta.miss.is_none());
}

// ------------------------------------------------------------------ coglet

#[test]
fn coglet_dispatches_uris_and_buffers_telemetry() {
    let mut s = store(&[("git/pr", SkillKind::Recipe)]);
    let coglet = SkillsCoglet::new(SkillsConfig::new(CogAddr::new("cog://test/skills")));
    let msg: SkillsIn = serde_json::from_str(r#"{"Uri":{"raw":"/git/pr"}}"#).unwrap();
    let events: [Event<EventPayload<SkillsIn>>; 1] =
        [Event::msg("e1".to_string(), 1, 1, 101, None, msg)];
    let fx = coglet
        .handle_with_store(&events, &mut s, StepMeta::from_events(&events, 0))
        .unwrap();
    assert!(fx.outputs.iter().any(|o| matches!(
        o,
        SkillsOut::UriResult(r) if matches!(**r, UriReply::Read(_))
    )));
    let bytes = s.get(TELEMETRY_PATH).unwrap().expect("telemetry buffered");
    let tel: Telemetry = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(tel.read_count.get("git/pr"), Some(&1));
}
