//! Level 2 unit/integration suite: `Router` (`Presence`, `CellMail`) & `CogletGroup` supervision/probation.

use std::collections::{BTreeMap, BTreeSet};

use coglet_actors::{
    Actor, ActorException, AdaptedMember, AlarmKind, AuthenticatedSender, CellMail, CodeTreeHash,
    CogAddr, Coglet, CogletBundle, CogletGroup, DrainPolicy, Effects, Event, EventPayload,
    ExceptionKind, ForkPolicy, GroupIn, GroupOut, GroupPatchEnvelope, GroupPatchPlan, ManagedCell,
    Manifest, MemberMutation, MemberWiring, ObservationMode, PortSchema, ReplicaPolicy,
    RevisionState, RoleTag, Router, RouterIn, RouterOut, StepContext, TopologyAlarm,
    prepare_group_plan,
};

#[test]
fn observation_name_preserves_serialized_presence_messages() {
    let old =
        serde_json::json!({"SetPresence":{"Present":{"observer_session":"watcher","since_ms":7}}});
    let msg: RouterIn = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(msg).unwrap(), old);
    let old_mode: coglet_actors::PresenceMode = ObservationMode::Absent { last_seen_ms: 9 };
    assert_eq!(
        serde_json::to_value(old_mode).unwrap(),
        serde_json::json!({"Absent":{"last_seen_ms":9}})
    );
    let router = Router::default();
    assert_eq!(router.observation(), router.presence());
}

fn sender(addr: &str, role: RoleTag) -> Option<AuthenticatedSender> {
    Some(AuthenticatedSender {
        addr: CogAddr::new(addr),
        role,
        lane: None,
    })
}

#[test]
fn router_presence_gate_and_cell_mail_hop_and_cycle_guards() {
    let mut router = Router::new("operator");
    router.register_local(CogAddr::new("cog://athena/vulcan/coord/pool"));
    let mut ctx = StepContext::new(
        CogAddr::new("cog://athena/vulcan/router"),
        0,
        10,
        1,
        BTreeMap::new(),
    );

    // Non-operator SetPresence is rejected
    let unauth = router
        .handle(
            &[Event::msg(
                "e1",
                0,
                10,
                1,
                sender("cog://athena/vulcan/exec/builder", RoleTag::Builder),
                RouterIn::SetPresence(ObservationMode::Present {
                    observer_session: "s1".into(),
                    since_ms: 10,
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(
        unauth.outputs[0],
        RouterOut::UnauthorizedPresenceAttempt { .. }
    ));

    // Absent: routine buffers, stuck + 4-schema asks bypass immediately
    let fx = router
        .handle(
            &[
                Event::msg(
                    "e2",
                    1,
                    20,
                    2,
                    sender("cog://athena/vulcan/coord/pool", RoleTag::Coordinator),
                    RouterIn::ReportProgress {
                        stuck: false,
                        is_human_ask: false,
                        summary: "routine".into(),
                    },
                ),
                Event::msg(
                    "e3",
                    1,
                    21,
                    2,
                    sender("cog://athena/vulcan/coord/steward", RoleTag::Steward),
                    RouterIn::ReportProgress {
                        stuck: false,
                        is_human_ask: true,
                        summary: "ask".into(),
                    },
                ),
                Event::msg(
                    "e4",
                    1,
                    22,
                    2,
                    sender("cog://athena/vulcan/coord/pool", RoleTag::Coordinator),
                    RouterIn::ReportProgress {
                        stuck: true,
                        is_human_ask: false,
                        summary: "stuck".into(),
                    },
                ),
            ],
            &mut ctx,
        )
        .unwrap();
    assert_eq!(fx.outputs.len(), 2);

    // Operator FlushCheckIn drains routine digest
    let flush = router
        .handle(
            &[Event::msg(
                "e5",
                2,
                30,
                3,
                sender("cog://athena/operator", RoleTag::Operator),
                RouterIn::FlushCheckIn,
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(
        &flush.outputs[0],
        RouterOut::CheckInDigest { items, .. } if items.len() == 1 && items[0].summary == "routine"
    ));

    // CellMail hop 1 ok, hop 2 cycle A -> B -> A escalates, hop > 2 escalates
    let ok_mail = router
        .handle(
            &[Event::msg(
                "m1",
                3,
                40,
                4,
                sender("cog://athena/alpha/pool", RoleTag::Coordinator),
                RouterIn::SendCellMail(CellMail {
                    mail_id: "m1".into(),
                    to: CogAddr::new("cog://athena/beta/pool"),
                    root_lineage_id: "lin-1".into(),
                    hop_count: 0,
                    priority: 85,
                    contract_refs: vec![],
                    brief: "handoff".into(),
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(&ok_mail.outputs[0], RouterOut::DeliverCellMail(v) if v.mail.hop_count == 1));

    let cycle_mail = router
        .handle(
            &[Event::msg(
                "m2",
                4,
                50,
                5,
                sender("cog://athena/beta/pool", RoleTag::Coordinator),
                RouterIn::SendCellMail(CellMail {
                    mail_id: "m2".into(),
                    to: CogAddr::new("cog://athena/alpha/pool"),
                    root_lineage_id: "lin-1".into(),
                    hop_count: 1,
                    priority: 85,
                    contract_refs: vec![],
                    brief: "loop".into(),
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(
        &cycle_mail.outputs[0],
        RouterOut::EscalateMailLoop { reason, .. } if reason.contains("cycle")
    ));
}

#[derive(Clone)]
struct AdderActor;
impl Actor for AdderActor {
    type In = i32;
    type Out = i32;
    fn handle(
        &mut self,
        events: &[Event<EventPayload<i32>>],
        _ctx: &mut StepContext,
    ) -> Result<Effects<i32>, ActorException> {
        let mut out = Vec::new();
        for ev in events {
            if let EventPayload::Msg(v) = ev.payload {
                if v < 0 {
                    return Err(ActorException {
                        kind: ExceptionKind::InvariantViolation,
                        message: "negative input".into(),
                        retryable: true,
                    });
                }
                out.push(v + 1);
            }
        }
        Ok(Effects::with_outputs(out))
    }
}

#[derive(Clone)]
struct UpperActor;
impl Actor for UpperActor {
    type In = String;
    type Out = String;
    fn handle(
        &mut self,
        events: &[Event<EventPayload<String>>],
        _ctx: &mut StepContext,
    ) -> Result<Effects<String>, ActorException> {
        let mut out = Vec::new();
        for ev in events {
            if let EventPayload::Msg(s) = &ev.payload {
                out.push(s.to_ascii_uppercase());
            }
        }
        Ok(Effects::with_outputs(out))
    }
}

#[derive(Clone, Debug, PartialEq)]
enum HetIn {
    Num(i32),
    Txt(String),
}

#[derive(Clone, Debug, PartialEq)]
enum HetOut {
    Num(i32),
    Txt(String),
}

#[test]
fn coglet_group_heterogeneous_members_5m_lease_expiry_and_reversible_probation_rollback() {
    let r0 = CodeTreeHash::from_bytes_sha256(b"g0");
    let mut group_manifest = Manifest::minimal("exec_group");
    group_manifest.needs = vec!["caos.run".into()];
    let mut group = CogletGroup::<HetIn, HetOut>::new(
        CogAddr::new("cog://athena/vulcan/exec"),
        group_manifest,
        r0.clone(),
    );

    let b_adder = CogletBundle {
        code_rev: r0.clone(),
        manifest: Manifest::minimal("adder"),
        port_schema: PortSchema {
            in_schema: "HetIn".into(),
            out_schema: "HetOut".into(),
        },
    };
    let b_upper = CogletBundle {
        code_rev: r0.clone(),
        manifest: Manifest::minimal("upper"),
        port_schema: PortSchema {
            in_schema: "HetIn".into(),
            out_schema: "HetOut".into(),
        },
    };

    group.insert_member(
        "adder",
        b_adder,
        ReplicaPolicy::elastic_5m(3, 60_000),
        ForkPolicy::CoWForkable,
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://athena/vulcan/exec/adder"),
                Manifest::minimal("adder"),
                r0.clone(),
                AdderActor,
            ),
            |m| match m {
                HetIn::Num(n) => Some(*n),
                _ => None,
            },
            HetOut::Num,
        )),
    );
    group.insert_member(
        "upper",
        b_upper.clone(),
        ReplicaPolicy::Singleton,
        ForkPolicy::SharedCoordinator,
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://athena/vulcan/exec/upper"),
                Manifest::minimal("upper"),
                r0.clone(),
                UpperActor,
            ),
            |m| match m {
                HetIn::Txt(s) => Some(s.clone()),
                _ => None,
            },
            HetOut::Txt,
        )),
    );

    // Heterogeneous dispatch + 5m (300_000ms) lease supervision
    let fx = group
        .step(&[
            Event::msg(
                "e1",
                0,
                1_000,
                1,
                None,
                GroupIn::Targeted {
                    member_id: "adder".into(),
                    slot_id: Some(0),
                    msg: HetIn::Num(41),
                },
            ),
            Event::msg(
                "e2",
                0,
                1_000,
                1,
                None,
                GroupIn::Targeted {
                    member_id: "upper".into(),
                    slot_id: None,
                    msg: HetIn::Txt("ok".into()),
                },
            ),
            Event::msg(
                "e3",
                0,
                1_000,
                1,
                None,
                GroupIn::AcquireLease {
                    member_id: "adder".into(),
                    slot_id: 2,
                    lease_epoch: 9,
                    now_ms: 1_000,
                },
            ),
            Event::msg(
                "e4",
                0,
                301_000,
                1,
                None,
                GroupIn::HeartbeatTick { now_ms: 301_000 },
            ),
        ])
        .unwrap();
    assert!(fx.outputs.contains(&GroupOut::Domain {
        member_id: "adder".into(),
        slot_id: Some(0),
        out: HetOut::Num(42),
    }));
    assert!(fx.outputs.contains(&GroupOut::Domain {
        member_id: "upper".into(),
        slot_id: None,
        out: HetOut::Txt("OK".into()),
    }));
    assert!(fx.outputs.contains(&GroupOut::LeaseExpired {
        member_id: "adder".into(),
        slot_id: 2,
        lease_epoch: 9,
    }));

    // prepare_group_plan rejects cycles without mutating members
    let mut current = BTreeMap::new();
    current.insert(
        "a".into(),
        (
            r0.clone(),
            PortSchema {
                in_schema: "S".into(),
                out_schema: "S".into(),
            },
        ),
    );
    current.insert(
        "b".into(),
        (
            r0.clone(),
            PortSchema {
                in_schema: "S".into(),
                out_schema: "S".into(),
            },
        ),
    );
    let cyclic_plan = GroupPatchPlan {
        generation: 1,
        candidate_group_rev: CodeTreeHash::from_bytes_sha256(b"g1"),
        mutations: vec![],
        updated_routes: BTreeMap::from([
            ("a".into(), vec!["b".into()]),
            ("b".into(), vec!["a".into()]),
        ]),
    };
    assert_eq!(
        prepare_group_plan(&BTreeSet::new(), &current, &BTreeMap::new(), &cyclic_plan),
        Err(TopologyAlarm::CycleDetected)
    );

    // Reversible ApplyGroupPlan: AddMember("canary_helper") + RemoveMember("upper") -> Probation
    let g1 = CodeTreeHash::from_bytes_sha256(b"g1");
    let st = group
        .patch(GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
            generation: 1,
            candidate_group_rev: g1.clone(),
            mutations: vec![
                MemberMutation::AddMember {
                    member_id: "canary_helper".into(),
                    bundle: CogletBundle {
                        code_rev: g1.clone(),
                        manifest: Manifest::minimal("canary_helper"),
                        port_schema: b_upper.port_schema.clone(),
                    },
                    replicas: ReplicaPolicy::elastic_5m(2, 60_000),
                    fork_policy: ForkPolicy::CoWForkable,
                    wiring: MemberWiring::default(),
                },
                MemberMutation::RemoveMember {
                    member_id: "upper".into(),
                    expected_rev: r0.clone(),
                    drain: DrainPolicy::QuiesceActiveLeases,
                    reroute_inbound_to: None,
                },
            ],
            updated_routes: BTreeMap::new(),
        }))
        .unwrap();
    assert!(st.is_probation());
    assert!(group.has_member("canary_helper"));
    assert!(!group.has_member("upper"));

    // Attach cell to `added_in_probation` member; fault in probation raises `AlarmKind::ProbationException`!
    group.attach_member_cell(
        "canary_helper",
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://athena/vulcan/exec/canary_helper"),
                Manifest::minimal("canary_helper"),
                g1,
                AdderActor,
            ),
            |m| match m {
                HetIn::Num(n) => Some(*n),
                _ => None,
            },
            HetOut::Num,
        )),
    );
    let prob_fault = group
        .step(&[Event::msg(
            "pf",
            1,
            302_000,
            2,
            None,
            GroupIn::Targeted {
                member_id: "canary_helper".into(),
                slot_id: Some(1),
                msg: HetIn::Num(-5),
            },
        )])
        .unwrap();
    assert!(
        prob_fault
            .alarms
            .iter()
            .any(|a| a.kind == AlarmKind::ProbationException)
    );

    // RollbackGroupToLkg emits `MemberFaulted` for `added_in_probation` and restores `standby_removed` ("upper")!
    let rolled = group
        .patch(GroupPatchEnvelope::RollbackGroupToLkg {
            expected_generation: 1,
            reason: "canary_helper faulted".into(),
        })
        .unwrap();
    assert_eq!(rolled, RevisionState::Stable { active_rev: r0 });
    let drained = group.drain_pending_outputs();
    assert!(drained.iter().any(|o| matches!(
        o,
        GroupOut::MemberFaulted { member_id, .. } if member_id == "canary_helper"
    )));
    assert!(!group.has_member("canary_helper"));
    assert!(group.has_member("upper"));
    assert!(group.needs_boot_sync("upper"));
}
