//! HyperSkill acceptance: coordinated bundle retrieval, scope rejection, and the
//! normalized SQLite layout exercised in a real in-memory database.
use coglet_fast_loop::hyperskill::*;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}
fn capsule(id: &str, adapter: &str, domain: &str, caps: &[&str], excl: &[&str]) -> Capsule {
    Capsule {
        id: id.into(),
        revision: 1,
        scope: ScopeProfile {
            adapter_kinds: set(&[adapter]),
            required_capabilities: set(caps),
            domain_tags: set(&[domain]),
            negative_exclusions: set(excl),
        },
    }
}
fn member(id: &str, revision: u64) -> Member {
    Member {
        capsule_id: id.into(),
        revision,
    }
}
fn edge(id: &str, members: &[&str], pre: &[&str], post: &[&str]) -> Edge {
    Edge {
        id: id.into(),
        grounding: "ab".repeat(32),
        preconditions: set(pre),
        coglets: set(&["browser"]),
        tools: set(&["fetch"]),
        members: members.iter().map(|m| member(m, 1)).collect(),
        postconditions: set(post),
    }
}
fn ctx() -> ScopeContext {
    ScopeContext {
        adapter_kind: "browser".into(),
        capabilities: set(&["net.fetch", "dom.read"]),
        domain_tags: set(&["web"]),
        coglets: set(&["browser"]),
        tools: set(&["fetch"]),
        facts: set(&["logged_in"]),
    }
}
fn query(wanted: &[&str]) -> Query {
    Query {
        wanted: set(wanted),
        max_bundles: 8,
    }
}
fn store() -> Store {
    let mut s = Store::new();
    s.put_capsule(capsule("login", "browser", "web", &["dom.read"], &[]))
        .unwrap();
    s.put_capsule(capsule("scrape", "browser", "web", &["net.fetch"], &[]))
        .unwrap();
    s.put_capsule(capsule("summarize", "browser", "web", &[], &[]))
        .unwrap();
    s.put_capsule(capsule("ssh-deploy", "shell", "ops", &[], &[]))
        .unwrap();
    s.add_edge(edge(
        "report",
        &["scrape", "summarize"],
        &["logged_in"],
        &["report_ready"],
    ))
    .unwrap();
    s
}

#[test]
fn composite_task_returns_ordered_coordinated_bundle() {
    let got = store().retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    assert_eq!(got.bundles.len(), 1);
    assert_eq!(got.bundles[0].edge, "report");
    assert_eq!(got.bundles[0].capsules, ["scrape", "summarize"]);
    assert!(got.refused.is_empty() && !got.truncated);
}

#[test]
fn one_out_of_scope_member_refuses_the_whole_bundle() {
    let mut s = store();
    s.add_edge(edge(
        "mixed",
        &["scrape", "ssh-deploy"],
        &[],
        &["report_ready"],
    ))
    .unwrap();
    let got = s.retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    assert_eq!(
        got.bundles.iter().map(|b| &b.edge[..]).collect::<Vec<_>>(),
        ["report"]
    );
    assert_eq!(
        got.refused,
        [Refused {
            edge: "mixed".into(),
            reason: Refusal::AdapterMismatch {
                id: "ssh-deploy".into()
            }
        }]
    );
}

#[test]
fn injection_rejects_each_out_of_scope_kind() {
    let mut s = store();
    s.put_capsule(capsule("gated", "browser", "web", &["camera"], &[]))
        .unwrap();
    s.put_capsule(capsule("legal", "browser", "legal", &[], &[]))
        .unwrap();
    s.put_capsule(capsule("noisy", "browser", "web", &[], &["fetch"]))
        .unwrap();
    let c = ctx();
    assert!(s.inject(&c, "scrape").is_ok());
    assert_eq!(
        s.inject(&c, "ssh-deploy"),
        Err(Refusal::AdapterMismatch {
            id: "ssh-deploy".into()
        })
    );
    assert_eq!(
        s.inject(&c, "legal"),
        Err(Refusal::DomainMismatch { id: "legal".into() })
    );
    assert_eq!(
        s.inject(&c, "gated"),
        Err(Refusal::MissingCapability {
            id: "gated".into(),
            capability: "camera".into()
        })
    );
    assert_eq!(
        s.inject(&c, "noisy"),
        Err(Refusal::Excluded {
            id: "noisy".into(),
            token: "fetch".into()
        })
    );
    assert_eq!(
        s.inject(&c, "nope"),
        Err(Refusal::UnknownCapsule { id: "nope".into() })
    );
}

#[test]
fn injection_snapshot_replays_in_scope_and_out_of_scope() {
    let mut s = store();
    let c = ctx();
    let ok = s.inject_snapshot(&c, "scrape").unwrap();
    assert_eq!(ok.outcome, Ok(1));
    assert_eq!(ok.id, "scrape");
    assert!(hex64_digest(&ok.store) && hex64_digest(&ok.context));
    assert!(ok.replay(&s, &c).unwrap());
    let again = s.inject_snapshot(&c, "scrape").unwrap();
    assert_eq!(ok, again);

    let refused = s.inject_snapshot(&c, "ssh-deploy").unwrap();
    assert_eq!(
        refused.outcome,
        Err(Refusal::AdapterMismatch {
            id: "ssh-deploy".into()
        })
    );
    assert!(refused.replay(&s, &c).unwrap());
    assert_eq!(ok.store, refused.store);
    assert_eq!(ok.context, refused.context);

    let mut other = c.clone();
    other.adapter_kind = "shell".into();
    assert!(!ok.replay(&s, &other).unwrap());
    assert_eq!(
        s.inject_snapshot(&other, "scrape").unwrap().outcome,
        Err(Refusal::AdapterMismatch {
            id: "scrape".into()
        })
    );
    other.domain_tags = set(&["ops"]);
    assert!(
        s.inject_snapshot(&other, "ssh-deploy")
            .unwrap()
            .outcome
            .is_ok()
    );
    other = c.clone();
    other.capabilities.remove("net.fetch");
    let missing = s.inject_snapshot(&other, "scrape").unwrap();
    assert_eq!(
        missing.outcome,
        Err(Refusal::MissingCapability {
            id: "scrape".into(),
            capability: "net.fetch".into()
        })
    );
    assert!(missing.replay(&s, &other).unwrap());
    assert!(!ok.replay(&s, &other).unwrap());
    let bytes = serde_json::to_vec(&missing).unwrap();
    let restored: InjectionSnapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, missing);
    assert!(restored.replay(&s, &other).unwrap());
    let rebuilt = Store::from_tables(&s.to_tables()).unwrap();
    assert_eq!(s.digest().unwrap(), rebuilt.digest().unwrap());
    assert!(ok.replay(&rebuilt, &c).unwrap());
    let mut tampered = ok.clone();
    tampered.outcome = Ok(2);
    assert!(!tampered.replay(&s, &c).unwrap());
    let mut tampered = missing;
    tampered.outcome = Ok(1);
    assert!(!tampered.replay(&s, &other).unwrap());
    // Every current context field participates, even when admission is unchanged.
    other = c.clone();
    other.facts.insert("extra_fact".into());
    assert!(!ok.replay(&s, &other).unwrap());
    assert!(s.inject(&other, "scrape").is_ok());

    s.put_capsule(capsule("extra", "browser", "web", &[], &[]))
        .unwrap();
    assert!(!ok.replay(&s, &c).unwrap());
}

fn hex64_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[test]
fn negative_exclusion_overrides_otherwise_matching_scope() {
    let mut s = Store::new();
    s.put_capsule(capsule("c", "browser", "web", &[], &["payments"]))
        .unwrap();
    let mut c = ctx();
    assert!(s.inject(&c, "c").is_ok());
    c.domain_tags.insert("payments".into());
    assert!(matches!(s.inject(&c, "c"), Err(Refusal::Excluded { .. })));
}

#[test]
fn unmet_preconditions_and_missing_requirements_refuse() {
    let s = store();
    let mut c = ctx();
    c.facts.clear();
    let got = s.retrieve(&c, &query(&["report_ready"])).unwrap();
    assert_eq!(
        got.refused[0].reason,
        Refusal::PreconditionUnmet {
            atom: "logged_in".into()
        }
    );
    let mut c = ctx();
    c.tools.clear();
    assert_eq!(
        s.retrieve(&c, &query(&["report_ready"])).unwrap().refused[0].reason,
        Refusal::MissingTool {
            name: "fetch".into()
        }
    );
    let mut c = ctx();
    c.coglets.clear();
    assert_eq!(
        s.retrieve(&c, &query(&["report_ready"])).unwrap().refused[0].reason,
        Refusal::MissingCoglet {
            name: "browser".into()
        }
    );
}

#[test]
fn wanted_must_be_covered_and_ties_order_by_size_then_id() {
    let mut s = store();
    s.add_edge(edge(
        "zz-short",
        &["summarize"],
        &[],
        &["report_ready", "summary"],
    ))
    .unwrap();
    s.add_edge(edge(
        "aa-long",
        &["login", "scrape", "summarize"],
        &[],
        &["report_ready"],
    ))
    .unwrap();
    let got = s.retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    let ids: Vec<_> = got.bundles.iter().map(|b| b.edge.as_str()).collect();
    assert_eq!(ids, ["zz-short", "report", "aa-long"]);
    let both = s
        .retrieve(&ctx(), &query(&["report_ready", "summary"]))
        .unwrap();
    assert_eq!(both.bundles.len(), 1);
    assert!(
        s.retrieve(&ctx(), &query(&["nothing"]))
            .unwrap()
            .bundles
            .is_empty()
    );
}

#[test]
fn revised_capsule_makes_pinned_edges_stale() {
    let mut s = store();
    let mut v2 = capsule("scrape", "browser", "web", &["net.fetch"], &[]);
    assert_eq!(
        s.put_capsule(v2.clone()),
        Err(Invalid::NotNewer("scrape".into()))
    );
    v2.revision = 2;
    s.put_capsule(v2).unwrap();
    let got = s.retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    assert!(got.bundles.is_empty());
    assert_eq!(
        got.refused[0].reason,
        Refusal::Stale {
            id: "scrape".into(),
            pinned: 1,
            current: 2
        }
    );
}

#[test]
fn invalid_records_and_bounds_are_rejected() {
    let mut s = store();
    let mut bad = capsule("x", "browser", "web", &[], &[]);
    bad.scope.adapter_kinds.clear();
    assert_eq!(s.put_capsule(bad), Err(Invalid::Empty("adapter_kinds")));
    assert_eq!(
        s.put_capsule(capsule("Bad Id", "browser", "web", &[], &[])),
        Err(Invalid::Name("capsule.id"))
    );
    assert_eq!(
        s.add_edge(edge("report", &["scrape"], &[], &["a"])),
        Err(Invalid::Duplicate("report".into()))
    );
    assert_eq!(
        s.add_edge(edge("e1", &["ghost"], &[], &["a"])),
        Err(Invalid::Unknown("ghost".into()))
    );
    assert_eq!(
        s.add_edge(edge("e2", &["scrape", "scrape"], &[], &["a"])),
        Err(Invalid::Duplicate("scrape".into()))
    );
    let mut stale = edge("e3", &["scrape"], &[], &["a"]);
    stale.members[0].revision = 9;
    assert_eq!(s.add_edge(stale), Err(Invalid::Stale("scrape".into())));
    let mut ungrounded = edge("e4", &["scrape"], &[], &["a"]);
    ungrounded.grounding = "not-a-digest".into();
    assert_eq!(s.add_edge(ungrounded), Err(Invalid::Grounding));
    assert_eq!(
        s.add_edge(edge("e5", &["scrape"], &[], &[])),
        Err(Invalid::Empty("postconditions"))
    );
    let many: Vec<String> = (0..=MAX_MEMBERS).map(|i| format!("m{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(
        s.add_edge(edge("e6", &refs, &[], &["a"])),
        Err(Invalid::Bound("members"))
    );
    assert_eq!(
        s.retrieve(&ctx(), &query(&[])),
        Err(Invalid::Empty("wanted"))
    );
}

#[test]
fn bundle_output_is_clamped_and_truncation_flagged() {
    let mut s = store();
    for i in 0..3 {
        s.add_edge(edge(
            &format!("alt{i}"),
            &["summarize"],
            &[],
            &["report_ready"],
        ))
        .unwrap();
    }
    let q = Query {
        wanted: set(&["report_ready"]),
        max_bundles: 2,
    };
    let got = s.retrieve(&ctx(), &q).unwrap();
    assert_eq!(got.bundles.len(), 2);
    assert!(got.truncated);
}

#[test]
fn retrieval_is_deterministic_and_pure() {
    let s = store();
    let a = s.retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    let b = s.retrieve(&ctx(), &query(&["report_ready"])).unwrap();
    assert_eq!(a, b);
    assert_eq!(s.len(), (4, 1));
}

fn save(db: &Connection, t: &Tables) {
    db.execute_batch(SCHEMA_SQL).unwrap();
    for (id, rev) in &t.capsules {
        db.execute(
            "INSERT INTO hs_capsule VALUES(?1,?2)",
            params![id, *rev as i64],
        )
        .unwrap();
    }
    for (a, b, c) in &t.scope {
        db.execute(
            "INSERT INTO hs_capsule_scope VALUES(?1,?2,?3)",
            params![a, b, c],
        )
        .unwrap();
    }
    for (id, g) in &t.edges {
        db.execute("INSERT INTO hs_edge VALUES(?1,?2)", params![id, g])
            .unwrap();
    }
    for (a, b, c) in &t.atoms {
        db.execute(
            "INSERT INTO hs_edge_atom VALUES(?1,?2,?3)",
            params![a, b, c],
        )
        .unwrap();
    }
    for (a, b, c) in &t.requirements {
        db.execute(
            "INSERT INTO hs_edge_requirement VALUES(?1,?2,?3)",
            params![a, b, c],
        )
        .unwrap();
    }
    for (e, p, c, r) in &t.members {
        db.execute(
            "INSERT INTO hs_edge_member VALUES(?1,?2,?3,?4)",
            params![e, *p as i64, c, *r as i64],
        )
        .unwrap();
    }
}
fn triples(db: &Connection, sql: &str) -> Vec<(String, String, String)> {
    let mut st = db.prepare(sql).unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn sqlite_tables_round_trip_and_enforce_integrity() {
    let original = store();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    save(&db, &original.to_tables());

    let loaded = Tables {
        capsules: db
            .prepare("SELECT id, revision FROM hs_capsule")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))
            .unwrap()
            .map(Result::unwrap)
            .collect(),
        scope: triples(&db, "SELECT capsule_id, kind, value FROM hs_capsule_scope"),
        edges: db
            .prepare("SELECT id, grounding FROM hs_edge")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect(),
        atoms: triples(&db, "SELECT edge_id, kind, atom FROM hs_edge_atom"),
        requirements: triples(&db, "SELECT edge_id, kind, name FROM hs_edge_requirement"),
        members: db
            .prepare("SELECT edge_id, position, capsule_id, capsule_revision FROM hs_edge_member")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get(2)?,
                    r.get::<_, i64>(3)? as u64,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect(),
    };
    let rebuilt = Store::from_tables(&loaded).unwrap();
    assert_eq!(rebuilt, original);
    assert_eq!(
        rebuilt.retrieve(&ctx(), &query(&["report_ready"])).unwrap(),
        original
            .retrieve(&ctx(), &query(&["report_ready"]))
            .unwrap()
    );

    // The database itself rejects a dangling member and an unknown scope kind.
    assert!(
        db.execute(
            "INSERT INTO hs_edge_member VALUES('report',9,'ghost',1)",
            []
        )
        .is_err()
    );
    assert!(
        db.execute(
            "INSERT INTO hs_capsule_scope VALUES('login','vibes','x')",
            []
        )
        .is_err()
    );
}

#[test]
fn from_tables_rejects_tampered_rows() {
    let good = store().to_tables();
    let mut t = good.clone();
    t.members[0].2 = "ghost".into();
    assert_eq!(
        Store::from_tables(&t),
        Err(Invalid::Unknown("ghost".into()))
    );
    let mut t = good.clone();
    t.members[1].1 = 5;
    assert_eq!(Store::from_tables(&t), Err(Invalid::Row("member.position")));
    let mut t = good.clone();
    t.scope[0].1 = "vibes".into();
    assert_eq!(Store::from_tables(&t), Err(Invalid::Row("scope.kind")));
    let mut t = good.clone();
    t.scope
        .push(("ghost".into(), "domain_tag".into(), "web".into()));
    assert_eq!(Store::from_tables(&t), Err(Invalid::Row("scope")));
    let mut t = good.clone();
    t.capsules.push(("login".into(), 1));
    assert_eq!(
        Store::from_tables(&t),
        Err(Invalid::Duplicate("login".into()))
    );
    let mut t = good;
    t.members[0].3 = 7;
    assert_eq!(Store::from_tables(&t), Err(Invalid::Stale("scrape".into())));
}

#[test]
fn stale_edges_survive_a_store_reload_and_stay_refused() {
    let mut s = store();
    let mut v2 = capsule("scrape", "browser", "web", &["net.fetch"], &[]);
    v2.revision = 2;
    s.put_capsule(v2).unwrap();
    let reloaded = Store::from_tables(&s.to_tables()).unwrap();
    assert_eq!(reloaded, s);
    let got = reloaded
        .retrieve(&ctx(), &query(&["report_ready"]))
        .unwrap();
    assert!(got.bundles.is_empty());
    assert!(matches!(got.refused[0].reason, Refusal::Stale { .. }));
}
