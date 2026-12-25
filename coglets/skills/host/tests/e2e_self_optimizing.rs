//! End to end: a CAOS tree mounted as the `/data` of `ManagedCell<SkillsCoglet>` inside
//! `SelfOptimizing<CogletGroup>`, with the host applying each cohort's `TreeDelta`.
//! Wasm guest parity with `SnapshotSkillsView` is in `coglets/skills/tests/compiled.rs`.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use coglet_actors::{
    AlarmKind, AlarmSeverity, CodeTreeHash, CogAddr, Coglet, CogletBundle, CogletGroup, CohortTag,
    CorpusRev, Effects, Event, FactoryGateReport, ForkPolicy, GroupIn, GroupOut,
    GroupPatchEnvelope, GroupPatchPlan, ManagedCell, Manifest, OptIn, OptOut, PortSchema,
    ReplicaPolicy, SelfOptimizing,
};
use coglet_skills::model::decode_json;
use coglet_skills::{
    ConsolidationReason, HealthStatus, Outcome, SearchHit, SearchRequest, SkillStats, SkillStatus,
    SkillStore, SkillsCoglet, SkillsConfig, SkillsIn, SkillsOut, Telemetry,
};
use coglet_skills_host::{CaosTreeStore, SnapshotSkillsView};
use common::rec;

type Out = OptOut<GroupOut<SkillsOut>>;

struct Host {
    opt: SelfOptimizing<CogletGroup<SkillsIn, SkillsOut>>,
    tree: CaosTreeStore,
    step: u64,
}

impl Host {
    /// One message to the skills member. Returns the effects and whether any output reached the
    /// live tree.
    fn send(&mut self, variant: Option<CohortTag>, msg: SkillsIn) -> (Effects<Out>, bool) {
        self.step += 1;
        let msg = OptIn::Domain {
            variant,
            msg: GroupIn::Targeted {
                member_id: "skills".into(),
                slot_id: None,
                msg,
            },
        };
        let event = Event::msg(
            format!("e{}", self.step),
            self.step,
            self.step,
            7,
            None,
            msg,
        );
        let fx = self.opt.step(&[event]).unwrap();
        let mut applied = false;
        for out in &fx.outputs {
            let (variant_tag, out) = domain(out);
            let out: OptOut<SkillsOut> = OptOut::Domain {
                variant_tag,
                out: out.clone(),
            };
            applied |= self.tree.apply_opt_output(&out).unwrap();
        }
        (fx, applied)
    }

    fn lkg(&mut self, msg: SkillsIn) -> Effects<Out> {
        self.send(None, msg).0
    }

    /// The single non-`TreeDelta` reply to `msg`.
    fn ask(&mut self, msg: SkillsIn) -> SkillsOut {
        let fx = self.lkg(msg);
        let mut replies = replies(&fx);
        assert_eq!(replies.len(), 1, "{replies:?}");
        replies.remove(0)
    }

    fn search(&mut self, query: &str) -> Vec<SearchHit> {
        match self.ask(SkillsIn::Search(req(query))) {
            SkillsOut::SearchResult(hits) => hits,
            other => panic!("{other:?}"),
        }
    }

    fn stats(&self, path: &str) -> Option<SkillStats> {
        fs::read(self.tree.root().join(format!("stats/{path}.json")))
            .ok()
            .map(|b| SkillStats::decode(&b).unwrap())
    }

    fn telemetry(&self) -> Telemetry {
        let bytes = fs::read(self.tree.root().join("index/telemetry.json")).unwrap();
        decode_json(&bytes, 32 * 1024, "telemetry").unwrap()
    }
}

fn domain(out: &Out) -> (CohortTag, &SkillsOut) {
    match out {
        OptOut::Domain {
            variant_tag,
            out: GroupOut::Domain { out, .. },
        } => (variant_tag.clone(), out),
        other => panic!("{other:?}"),
    }
}

fn replies(fx: &Effects<Out>) -> Vec<SkillsOut> {
    fx.outputs
        .iter()
        .map(|o| domain(o).1.clone())
        .filter(|o| !matches!(o, SkillsOut::TreeDelta { .. }))
        .collect()
}

fn req(query: &str) -> SearchRequest {
    SearchRequest {
        query: query.into(),
        ..Default::default()
    }
}

fn dump(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn go(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                go(base, &path, out);
            } else {
                let rel = path.strip_prefix(base).unwrap().to_str().unwrap();
                out.insert(rel.to_owned(), fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

fn view(root: &Path) -> SnapshotSkillsView {
    let files = dump(root)
        .into_iter()
        .map(|(p, b)| (format!("/data/{p}"), hex::encode(b)))
        .collect();
    SnapshotSkillsView::from_runtime_snapshot(&coglet_runtime::Snapshot::new(files).unwrap())
}

/// Records written as files (as a Git merge leaves them), indexed, then mounted into the cell.
fn boot(root: &Path) -> Host {
    let mut tree = CaosTreeStore::new(root);
    for path in ["git/pr", "git/merge", "git/log", "git/deploy", "web/fetch"] {
        let mut record = rec(path, &[]);
        record.params_schema =
            serde_json::json!({"type":"object","properties":{"tier2only":{"type":"string"}}});
        tree.put(&format!("skills/{path}.json"), &record.encode().unwrap())
            .unwrap();
    }
    tree.rebuild_index().unwrap();

    let addr = CogAddr::new("cog://skills");
    let rev = CodeTreeHash::from_bytes_sha256(b"skills-v1");
    let manifest = Manifest::minimal("skills");
    let mut config = SkillsConfig::new(addr.clone());
    config.category_bloat_threshold = 2;
    let cell = ManagedCell::new(
        addr,
        manifest.clone(),
        rev.clone(),
        SkillsCoglet::new(config),
    )
    .with_data(dump(root));
    let mut group = CogletGroup::new(CogAddr::new("cog://group"), manifest.clone(), rev.clone());
    group.insert_member(
        "skills",
        CogletBundle {
            code_rev: rev,
            manifest,
            port_schema: PortSchema {
                in_schema: "skills.in".into(),
                out_schema: "skills.out".into(),
            },
        },
        ReplicaPolicy::Singleton,
        ForkPolicy::CoWForkable,
        Box::new(cell),
    );
    Host {
        opt: SelfOptimizing::for_group(CogAddr::new("cog://opt"), group, |_| SkillsIn::Summary),
        tree,
        step: 0,
    }
}

#[test]
fn caos_tree_through_self_optimizing_group_with_canary_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = boot(dir.path());

    // ---- BootSync, then Tier 0 and Tier 1.
    let sync = host.tree.build_boot_sync(CorpusRev("r1".into())).unwrap();
    let booted = host.lkg(sync);
    assert_eq!(replies(&booted), [SkillsOut::Synced { rev: "r1".into() }]);
    let timer_id = booted.timers[0].timer_id.clone();

    let SkillsOut::Summary(summary) = host.ask(SkillsIn::Summary) else {
        panic!("no summary")
    };
    assert_eq!(summary.total_active, 5);
    assert_eq!(
        summary.categories,
        BTreeMap::from([("git".into(), 4), ("web".into(), 1)])
    );
    assert!(serde_json::to_vec(&summary).unwrap().len() <= 1024);

    let hits = host.search("");
    assert_eq!(hits.len(), 5);
    let tier1 = serde_json::to_string(&hits).unwrap();
    assert!(!tier1.contains("params_schema") && !tier1.contains("tier2only"));

    // ---- Tier 2 and health transitions.
    let SkillsOut::Read(read) = host.ask(SkillsIn::Read {
        path: "git/deploy".into(),
    }) else {
        panic!("no read")
    };
    assert!(read.record.params_schema.to_string().contains("tier2only"));

    for call_seq in 1..=6 {
        let fx = host.lkg(SkillsIn::RecordOutcome(Outcome {
            path: "git/deploy".into(),
            revision: 1,
            episode: 1,
            call_seq,
            success: false,
            aborted: false,
            score_permille: -1000,
            duration_ms: 5,
            error_kind: Some("boom".into()),
            step: call_seq,
        }));
        let stats = host.stats("git/deploy").unwrap();
        assert_eq!(stats.failures, call_seq);
        let health = match call_seq {
            1..3 => HealthStatus::Healthy,
            3..6 => HealthStatus::Degraded,
            _ => HealthStatus::Quarantined,
        };
        assert_eq!(stats.health, health, "call {call_seq}");
        let repair = replies(&fx)
            .iter()
            .any(|o| matches!(o, SkillsOut::RepairSuggested { path, .. } if path == "git/deploy"));
        assert_eq!(repair, call_seq == 3 || call_seq == 6, "call {call_seq}");
        let alarm = match call_seq {
            3 => Some(("skill_degraded", AlarmSeverity::Warning)),
            6 => Some(("skill_quarantined", AlarmSeverity::Critical)),
            _ => None,
        };
        let got: Vec<_> = fx
            .alarms
            .iter()
            .map(|a| (a.kind.clone(), a.severity))
            .collect();
        let want: Vec<_> = alarm
            .into_iter()
            .map(|(k, s)| (AlarmKind::Custom(k.into()), s))
            .collect();
        assert_eq!(got, want, "call {call_seq}");
    }
    assert!(
        host.search("")
            .iter()
            .all(|h| h.entry.canonical_path != "git/deploy")
    );

    // ---- Read-only view over the same tree answers like the cell and writes nothing.
    let before = dump(dir.path());
    let mut snapshot = view(dir.path());
    let view_summary = snapshot.summary().unwrap().0;
    let view_hits = snapshot.search(&req("fetch")).unwrap().0;
    let view_read = snapshot.read("web/fetch").unwrap().0;
    assert_eq!(dump(dir.path()), before);
    assert!(!before.contains_key("inbox.jsonl"));
    assert_eq!(
        host.ask(SkillsIn::Summary),
        SkillsOut::Summary(view_summary)
    );
    assert_eq!(host.search("fetch"), view_hits);
    assert_eq!(
        host.ask(SkillsIn::Read {
            path: "web/fetch".into()
        }),
        SkillsOut::Read(Box::new(view_read))
    );

    // ---- Maintenance: flush buffered counters, report the gap and the bloat.
    for _ in 0..3 {
        assert!(host.search("zzzz-no-such").is_empty());
    }
    let buffered = host.telemetry();
    let (hits, reads) = (
        buffered.search_hits["web/fetch"],
        buffered.read_count["web/fetch"],
    );
    assert!(host.stats("web/fetch").is_none());
    let tick = host.lkg(SkillsIn::MaintenanceTick { timer_id });
    let stats = host.stats("web/fetch").unwrap();
    assert_eq!((stats.search_hits, stats.read_count), (hits, reads));
    let flushed = host.telemetry();
    assert!(flushed.search_hits.is_empty() && flushed.read_count.is_empty());
    let out = replies(&tick);
    assert!(out.contains(&SkillsOut::GapDetected {
        query: "zzzz-no-such".into(),
        misses: 3
    }));
    assert!(out.iter().any(|o| matches!(
        o,
        SkillsOut::ConsolidationProposed {
            reason: ConsolidationReason::CategoryBloat,
            ..
        }
    )));

    // ---- A canary's mutation never reaches the live tree or the live cell.
    host.opt
        .start_group_canary(
            1,
            GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
                generation: 1,
                candidate_group_rev: CodeTreeHash::from_bytes_sha256(b"skills-v2"),
                mutations: vec![],
                updated_routes: BTreeMap::new(),
            }),
            &FactoryGateReport {
                candidate_id: "c1".into(),
                build_passed: true,
                journal_replay_passed: true,
                cache_hit_preserved: true,
            },
            None,
        )
        .unwrap();
    let live = dump(dir.path());
    let (fx, applied) = host.send(
        Some(CohortTag::Canary(1)),
        SkillsIn::DeprecateSkill {
            path: "web/fetch".into(),
        },
    );
    assert!(!applied);
    assert!(fx.outputs.iter().any(|o| matches!(
        domain(o),
        (CohortTag::Canary(1), SkillsOut::TreeDelta { .. })
    )));
    assert!(
        fx.outputs
            .iter()
            .all(|o| domain(o).0 == CohortTag::Canary(1))
    );
    assert_eq!(dump(dir.path()), live);
    let SkillsOut::Read(read) = host.ask(SkillsIn::Read {
        path: "web/fetch".into(),
    }) else {
        panic!("the live cell lost web/fetch")
    };
    assert_eq!(read.record.status, SkillStatus::Active);
}
