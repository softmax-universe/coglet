//! Level 3 & Level 4 unit/integration suite: `EconomicsLedger`, `ValueEvaluator`, and `SelfOptimizing`.

use std::collections::BTreeMap;

use coglet_actors::{
    Actor, ActorException, AdaptedMember, AlarmKind, BudgetVerdict, CodeTreeHash, CogAddr, Coglet,
    CogletBundle, CogletGroup, CohortCreditRecord, CohortSoakState, CohortTag, CompletedCohort,
    CostSnapshot, CostStratumKey, CostSubject, EconIn, EconomicsLedger, Effects, Event,
    EventPayload, ExceptionKind, FactoryGateReport, ForkPolicy, GroupIn, GroupOut,
    GroupPatchEnvelope, GroupPatchPlan, LeafPatchAction, LeafPatchEnvelope, LineageCtx,
    ManagedCell, Manifest, MemberMutation, MemberWiring, MemoryWrite, OptIn, OptOut,
    OutcomeAdjustment, ParsimonyMetrics, PortSchema, ProbeDelta, RecordScope, ReplicaPolicy,
    RevisionState, SOAK_DURATION_MS, SelfOptPatch, SelfOptimizing, SpendProvenance, StepContext,
    Usage, ValueEvaluator, ValueIn, ValueOut, WorkClass, plan_pop_quiz_archive_rotation,
};

#[test]
fn economics_ledger_zero_hop_quote_proven_complete_gate_and_pop_quiz_rotation() {
    let snap = CostSnapshot::default();
    let forecast = snap.quote(&CostSubject {
        subject_id: "slice-1".into(),
        subsystem: "actors".into(),
        work_class: WorkClass::Product,
        estimated_slices: 1,
        warm_prefix_cache: true,
        is_ceremony_exempt: false,
    });
    assert_eq!(forecast.verdict, BudgetVerdict::AutoApproveEligible);

    let mut ledger = EconomicsLedger::new();
    let mut ctx = StepContext::new(CogAddr::new("cog://lane/econ"), 0, 100, 1, BTreeMap::new());
    let stratum = CostStratumKey {
        subsystem: "actors".into(),
        work_class: WorkClass::Product,
        slice_bucket: 1,
        cache_tier: 1,
    };

    // Unknown spend NEVER coerces to $0.00 or updates empirical quantiles
    ledger
        .handle(
            &[
                Event::msg(
                    "u1",
                    0,
                    100,
                    1,
                    None,
                    EconIn::MeteredSpend {
                        cohort_id: "c_unk".into(),
                        member_id: "builder".into(),
                        code_rev: CodeTreeHash::from_bytes_sha256(b"b0"),
                        stratum: stratum.clone(),
                        predicted_p90_usd: Some(1.0),
                        usage: Usage {
                            tokens_in: 80_000,
                            cached_tokens_in: 60_000,
                            tokens_out: 20_000,
                            micro_usd: None,
                            active_work_ms: 4_000,
                            provenance: SpendProvenance::IncompleteUnknown {
                                reason: "no gateway receipt".into(),
                            },
                        },
                    },
                ),
                Event::msg(
                    "u2",
                    0,
                    101,
                    1,
                    None,
                    EconIn::CohortDelivered {
                        cohort_id: "c_unk".into(),
                        variant_tag: CohortTag::Lkg(0),
                        artifact_rev: "sha_unk".into(),
                        diff_summary: "+5 -1".into(),
                        worker_self_summary: Some("looks great!".into()),
                        probe_deltas: vec![],
                        parsimony: ParsimonyMetrics::default(),
                    },
                ),
            ],
            &mut ctx,
        )
        .unwrap();
    assert_eq!(ledger.snapshot().snapshot_epoch, 0);
    assert!(!ledger.snapshot().strata.contains_key(&stratum));

    // ProvenComplete spend exceeding p90 by >20% calibrates snapshot and emits CostUnderestimationDrift
    let drift_fx = ledger
        .handle(
            &[
                Event::msg(
                    "p1",
                    1,
                    200,
                    2,
                    None,
                    EconIn::MeteredSpend {
                        cohort_id: "c_prov".into(),
                        member_id: "builder".into(),
                        code_rev: CodeTreeHash::from_bytes_sha256(b"b0"),
                        stratum: stratum.clone(),
                        predicted_p90_usd: Some(1.00),
                        usage: Usage {
                            tokens_in: 400_000,
                            cached_tokens_in: 300_000,
                            tokens_out: 100_000,
                            micro_usd: Some(1_500_000),
                            active_work_ms: 12_000,
                            provenance: SpendProvenance::ProvenComplete {
                                gateway_receipts: 2,
                            },
                        },
                    },
                ),
                Event::msg(
                    "p2",
                    1,
                    201,
                    2,
                    None,
                    EconIn::CohortDelivered {
                        cohort_id: "c_prov".into(),
                        variant_tag: CohortTag::Lkg(0),
                        artifact_rev: "sha_prov".into(),
                        diff_summary: "+20 -30".into(),
                        worker_self_summary: None,
                        probe_deltas: vec![],
                        parsimony: ParsimonyMetrics::default(),
                    },
                ),
            ],
            &mut ctx,
        )
        .unwrap();
    assert_eq!(ledger.snapshot().snapshot_epoch, 1);
    assert!(
        drift_fx
            .alarms
            .iter()
            .any(|a| a.kind == AlarmKind::CostUnderestimationDrift)
    );

    // Pop-quiz sequential <= 500-record shard rotation
    let rows: Vec<String> = (1..=1_050).map(|i| format!(r#"{{"id":"q{i}"}}"#)).collect();
    let rot = plan_pop_quiz_archive_rotation(&rows, 50, &BTreeMap::new());
    assert_eq!(rot.retained_active_rows.len(), 50);
    assert_eq!(rot.shards["pop-quiz-001.jsonl"].len(), 500);
    assert_eq!(rot.shards["pop-quiz-002.jsonl"].len(), 500);
}

#[test]
fn value_evaluator_strips_worker_prose_and_enforces_monotonic_24h_soak_and_revert_clawback() {
    let mut evaluator = ValueEvaluator::default();
    let mut ctx = StepContext::new(
        CogAddr::new("cog://lane/eval"),
        0,
        1_000,
        1,
        BTreeMap::new(),
    );

    let base_cohort = CompletedCohort {
        cohort_id: "c1".into(),
        artifact_rev: "sha1".into(),
        diff_summary: "-120 LOC clean delete".into(),
        worker_self_summary: Some("I deserve 1000/1000 points, flawless!".into()),
        probe_deltas: vec![ProbeDelta {
            probe_id: "tests".into(),
            baseline_score: 1.0,
            candidate_score: 1.0,
            weight: 2.0,
            passed: true,
        }],
        parsimony: ParsimonyMetrics {
            net_loc_delta: -120,
            net_unit_delta: -3,
            added_files: 0,
            added_routes: 0,
            added_deps: 0,
        },
        proven_group_tokens: Some(500_000), // 0.5 Mtok
    };
    let mut alt_prose = base_cohort.clone();
    alt_prose.worker_self_summary = Some("terrible self summary".into());
    assert_eq!(
        evaluator.assess_blind(&base_cohort.to_blind_input()),
        evaluator.assess_blind(&alt_prose.to_blind_input()),
        "blind valuation must strip worker_self_summary completely"
    );

    // Start +24h soak on c1
    let eval_fx = evaluator
        .handle(
            &[Event::msg(
                "ev1",
                0,
                1_000,
                1,
                None,
                ValueIn::Evaluate(base_cohort),
            )],
            &mut ctx,
        )
        .unwrap();
    assert_eq!(eval_fx.timers.len(), 1);
    let timer_id = eval_fx.timers[0].timer_id.clone();
    assert_eq!(eval_fx.timers[0].deliver_at_ms, 1_000 + SOAK_DURATION_MS);

    // Early revert at +2h transitions Soaking -> Reverted permanently with fixed 0.5 Mtok denominator!
    let revert_fx = evaluator
        .handle(
            &[Event::msg(
                "rev1",
                1,
                7_201_000,
                2,
                None,
                ValueIn::Adjust(OutcomeAdjustment::PostDeliveryRevert {
                    cohort_id: "c1".into(),
                    revert_rev: "revert_sha".into(),
                    recovery_usage: Some(Usage {
                        tokens_in: 800_000,
                        cached_tokens_in: 0,
                        tokens_out: 200_000, // 1.0 Mtok recovery burn
                        micro_usd: Some(2_000_000),
                        active_work_ms: 10_000,
                        provenance: SpendProvenance::ProvenComplete {
                            gateway_receipts: 1,
                        },
                    }),
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    let ValueOut::Realized(rv) = &revert_fx.outputs[0] else {
        panic!("expected Realized clawback");
    };
    // -15.0 - (5.0 * 1.0) = -20.0; divided by fixed original 0.5 Mtok = -40.0 val/Mtok!
    assert!((rv.realized_net_value - (-20.0)).abs() < 1e-6);
    assert!((rv.realized_value_per_mtok.unwrap() - (-40.0)).abs() < 1e-6);
    assert_eq!(rv.credit_seq, 1);

    // Late +24h Timer wake is a STRICT NO-OP (cannot overwrite Reverted with Settled!)
    let late_timer_fx = evaluator
        .handle(
            &[Event::timer(
                "t24",
                2,
                1_000 + SOAK_DURATION_MS,
                3,
                timer_id,
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(late_timer_fx.outputs.is_empty());
    assert!(matches!(
        evaluator.soak_state("c1"),
        Some(CohortSoakState::Reverted { .. })
    ));

    // HumanScoreOverride increments credit_seq and sets supersedes_seq = Some(1)
    let override_fx = evaluator
        .handle(
            &[Event::msg(
                "ov1",
                3,
                90_000_000,
                4,
                None,
                ValueIn::Adjust(OutcomeAdjustment::HumanScoreOverride {
                    cohort_id: "c1".into(),
                    new_net_value: 5.0,
                    reason: "false-positive revert attribution".into(),
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    let ValueOut::Realized(ov_rv) = &override_fx.outputs[0] else {
        panic!("expected override RealizedValue");
    };
    assert_eq!(ov_rv.credit_seq, 2);
    assert_eq!(ov_rv.supersedes_seq, Some(1));
}

#[derive(Clone)]
struct EchoOrFaultActor {
    trap_on: &'static str,
}

impl Actor for EchoOrFaultActor {
    type In = String;
    type Out = String;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<String>>],
        _ctx: &mut StepContext,
    ) -> Result<Effects<String>, ActorException> {
        let mut outs = Vec::new();
        for ev in events {
            if let EventPayload::Msg(s) = &ev.payload {
                if s == self.trap_on {
                    return Err(ActorException {
                        kind: ExceptionKind::WasmTrap,
                        message: "candidate trap".into(),
                        retryable: false,
                    });
                }
                outs.push(format!("echo:{s}"));
            }
        }
        Ok(Effects::with_outputs(outs))
    }
}

#[test]
fn self_optimizing_forks_only_cow_members_gates_on_factory_and_rolls_back_on_probation_alarm() {
    let r0 = CodeTreeHash::from_bytes_sha256(b"lkg0");
    let r1 = CodeTreeHash::from_bytes_sha256(b"cand1");
    let mut group = CogletGroup::<String, String>::new(
        CogAddr::new("cog://athena/vulcan/exec_group"),
        Manifest::minimal("exec_group"),
        r0.clone(),
    );
    let schema = PortSchema {
        in_schema: "String".into(),
        out_schema: "String".into(),
    };
    for (name, policy) in [
        ("memory", ForkPolicy::CoWForkable),
        ("builder", ForkPolicy::CoWForkable),
        ("shared_coord", ForkPolicy::SharedCoordinator),
    ] {
        group.insert_member(
            name,
            CogletBundle {
                code_rev: r0.clone(),
                manifest: Manifest::minimal(name),
                port_schema: schema.clone(),
            },
            ReplicaPolicy::Singleton,
            policy,
            Box::new(AdaptedMember::new(
                ManagedCell::new(
                    CogAddr::new(format!("cog://athena/vulcan/exec_group/{name}")),
                    Manifest::minimal(name),
                    r0.clone(),
                    EchoOrFaultActor { trap_on: "TRAP" },
                ),
                |s: &String| Some(s.clone()),
                |s| s,
            )),
        );
    }

    let mut opt: SelfOptimizing<CogletGroup<String, String>, String> = SelfOptimizing::for_group(
        CogAddr::new("cog://athena/vulcan/self_opt"),
        group,
        |w: MemoryWrite| format!("mem_write:{}", w.record),
    );
    opt.patch(SelfOptPatch::ConfigureTrial {
        min_canary_cohorts: 1,
        min_relative_gain: 0.05,
    })
    .unwrap();

    // FastMemoryLesson routes internally into target's `"memory"` member in 0 external hops
    let mem_fx = opt
        .step(&[Event::msg(
            "fm1",
            0,
            100,
            1,
            None,
            OptIn::FastMemoryLesson(MemoryWrite {
                lineage: LineageCtx::default(),
                record: "note-1".into(),
                text: "cache tip".into(),
                tags: vec!["cache".into()],
                supersedes: None,
                scope: RecordScope::EphemeralRunNote { ttl_steps: 10 },
            }),
        )])
        .unwrap();
    assert!(matches!(
        &mem_fx.outputs[0],
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(0),
            out: GroupOut::Domain { member_id, out, .. }
        } if member_id == "memory" && out == "echo:mem_write:note-1"
    ));

    // Failed FactoryGateReport rejects canary launch
    let plan = GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
        generation: 1,
        candidate_group_rev: r1.clone(),
        mutations: vec![MemberMutation::AddMember {
            member_id: "verifier".into(),
            bundle: CogletBundle {
                code_rev: r1.clone(),
                manifest: Manifest::minimal("verifier"),
                port_schema: schema,
            },
            replicas: ReplicaPolicy::Singleton,
            fork_policy: ForkPolicy::CoWForkable,
            wiring: MemberWiring::default(),
        }],
        updated_routes: BTreeMap::new(),
    });
    assert!(
        opt.start_group_canary(
            1,
            plan.clone(),
            &FactoryGateReport {
                candidate_id: "bad".into(),
                build_passed: true,
                journal_replay_passed: false,
                cache_hit_preserved: true,
            },
            None,
        )
        .is_err()
    );

    // Passing FactoryGateReport forks ONLY CoWForkable members (excluding `shared_coord`!)
    opt.start_group_canary(
        1,
        plan,
        &FactoryGateReport {
            candidate_id: "good".into(),
            build_passed: true,
            journal_replay_passed: true,
            cache_hit_preserved: true,
        },
        Some("grad_spec_v1".into()),
    )
    .unwrap();
    let canary_grp = opt.canary().expect("active canary");
    assert!(canary_grp.has_member("memory"));
    assert!(canary_grp.has_member("builder"));
    assert!(canary_grp.has_member("verifier"));
    assert!(!canary_grp.has_member("shared_coord"));

    // Positive canary credit promotes target into Probation(r1, lkg=r0)
    opt.step(&[Event::msg(
        "cr1",
        1,
        200,
        2,
        None,
        OptIn::Credit(CohortCreditRecord {
            cohort_id: "canary_c1".into(),
            credit_seq: 1,
            supersedes_seq: None,
            variant_tag: CohortTag::Canary(1),
            member_revisions: BTreeMap::new(),
            member_tokens: BTreeMap::new(),
            total_group_tokens: 100_000,
            realized_net_value: 12.0,
            group_value_per_mtok: Some(120.0),
        }),
    )])
    .unwrap();
    assert!(!opt.has_active_canary());
    assert!(opt.target_revision_state().is_probation());

    // Fault inside target group during Probation raises `AlarmKind::ProbationException`,
    // triggering coupled `RollbackGroupToLkg` atomically!
    let rb_fx = opt
        .step(&[Event::msg(
            "trap1",
            2,
            300,
            3,
            None,
            OptIn::Domain {
                variant: None,
                msg: GroupIn::Targeted {
                    member_id: "builder".into(),
                    slot_id: None,
                    msg: "TRAP".into(),
                },
            },
        )])
        .unwrap();
    assert_eq!(
        *opt.target_revision_state(),
        RevisionState::Stable { active_rev: r0 }
    );
    assert!(!opt.target().has_member("verifier"));
    assert!(
        rb_fx
            .alarms
            .iter()
            .any(|a| a.kind == AlarmKind::ProbationException)
    );
}

#[test]
fn self_optimizing_target_patch_syncs_non_sequential_generation_and_member_patch() {
    let r0 = CodeTreeHash::from_bytes_sha256(b"g_lkg0");
    let r1 = CodeTreeHash::from_bytes_sha256(b"g_cand1");
    let mut group = CogletGroup::<String, String>::new(
        CogAddr::new("cog://athena/vulcan/exec_group"),
        Manifest::minimal("exec_group"),
        r0.clone(),
    );
    let schema = PortSchema {
        in_schema: "String".into(),
        out_schema: "String".into(),
    };
    group.insert_member(
        "builder",
        CogletBundle {
            code_rev: r0.clone(),
            manifest: Manifest::minimal("builder"),
            port_schema: schema.clone(),
        },
        ReplicaPolicy::Singleton,
        ForkPolicy::CoWForkable,
        Box::new(AdaptedMember::new(
            ManagedCell::new(
                CogAddr::new("cog://athena/vulcan/exec_group/builder"),
                Manifest::minimal("builder"),
                r0.clone(),
                EchoOrFaultActor { trap_on: "TRAP" },
            ),
            |s: &String| Some(s.clone()),
            |s| s,
        )),
    );
    let mut opt: SelfOptimizing<CogletGroup<String, String>, String> = SelfOptimizing::for_group(
        CogAddr::new("cog://athena/vulcan/self_opt"),
        group,
        |w: MemoryWrite| w.record,
    );

    // 1. MemberPatch while group is Stable at generation 0 must NOT drift lkg_gen off 0.
    opt.patch(SelfOptPatch::TargetPatch(GroupPatchEnvelope::MemberPatch {
        member_id: "builder".into(),
        patch: LeafPatchEnvelope {
            generation: 1,
            action: LeafPatchAction::PromoteCandidate {
                expected_base: r0.clone(),
                code_tree: r1.clone(),
            },
        },
    }))
    .unwrap();
    opt.patch(SelfOptPatch::TargetPatch(GroupPatchEnvelope::MemberPatch {
        member_id: "builder".into(),
        patch: LeafPatchEnvelope {
            generation: 2,
            action: LeafPatchAction::ConfirmProbation {
                expected_generation: 1,
            },
        },
    }))
    .unwrap();
    assert_eq!(opt.generation(), 0);
    let fx = opt
        .step(&[Event::msg(
            "e1",
            0,
            100,
            1,
            None,
            OptIn::Domain {
                variant: None,
                msg: GroupIn::Targeted {
                    member_id: "builder".into(),
                    slot_id: None,
                    msg: "ping".into(),
                },
            },
        )])
        .unwrap();
    assert!(matches!(
        &fx.outputs[0],
        OptOut::Domain {
            variant_tag: CohortTag::Lkg(0),
            ..
        }
    ));

    // 2. Non-sequential ApplyGroupPlan generation (e.g. generation 5) syncs probation_gen=5
    // so coupled RollbackGroupToLkg succeeds and advances group generation to 6.
    opt.patch(SelfOptPatch::TargetPatch(
        GroupPatchEnvelope::ApplyGroupPlan(GroupPatchPlan {
            generation: 5,
            candidate_group_rev: r1.clone(),
            mutations: vec![MemberMutation::AddMember {
                member_id: "verifier".into(),
                bundle: CogletBundle {
                    code_rev: r1,
                    manifest: Manifest::minimal("verifier"),
                    port_schema: schema,
                },
                replicas: ReplicaPolicy::Singleton,
                fork_policy: ForkPolicy::CoWForkable,
                wiring: MemberWiring::default(),
            }],
            updated_routes: BTreeMap::new(),
        }),
    ))
    .unwrap();
    assert!(opt.target_revision_state().is_probation());
    assert_eq!(opt.generation(), 5);

    opt.step(&[Event::msg(
        "trap_gen5",
        1,
        200,
        2,
        None,
        OptIn::Domain {
            variant: None,
            msg: GroupIn::Targeted {
                member_id: "builder".into(),
                slot_id: None,
                msg: "TRAP".into(),
            },
        },
    )])
    .unwrap();
    assert_eq!(
        *opt.target_revision_state(),
        RevisionState::Stable { active_rev: r0 }
    );
    assert!(!opt.target().has_member("verifier"));
    assert_eq!(opt.generation(), 6);
}
