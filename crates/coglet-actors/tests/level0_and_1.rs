//! Level 0 & Level 1 unit/integration suite for `coglet-actors`.

use std::collections::{BTreeMap, BTreeSet};

use coglet_actors::{
    Actor, ActorException, AuthenticatedSender, Budget, CodeTreeHash, CogAddr, Coglet,
    CompactionPolicy, ContextCompactor, CorpusRev, Effects, Event, EventPayload, ExceptionKind,
    Fault, JobIn, JobOut, LeafPatchAction, LeafPatchEnvelope, LineageCtx, ManagedCell, Manifest,
    MemoryCoglet, MemoryError, MemoryIn, MemoryOut, MemoryQuery, MemoryWrite, RawDelivery,
    RecordScope, RejectReason, RevisionState, RoleTag, SpendProvenance, StepContext, Usage,
    ValidJob, Worker, WorkerDriver, import_pop_quiz_jsonl, parse_json_rejecting_duplicate_keys,
};

#[derive(Clone, Debug)]
struct KvActor;

impl Actor for KvActor {
    type In = Result<(String, Vec<u8>), &'static str>;
    type Out = usize;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        let mut written = 0;
        for ev in events {
            if let EventPayload::Msg(msg) = &ev.payload {
                match msg {
                    Ok((k, v)) => {
                        ctx.write_data(k.clone(), v.clone());
                        written += 1;
                    }
                    Err(reason) => {
                        ctx.write_data("uncommitted", b"discarded".to_vec());
                        return Err(ActorException {
                            kind: ExceptionKind::InvariantViolation,
                            message: (*reason).to_owned(),
                            retryable: false,
                        });
                    }
                }
            }
        }
        Ok(Effects::with_outputs(vec![written]))
    }
}

#[test]
fn level0_deterministic_ids_usage_contagion_and_managed_cell_probation() {
    let mut c1 = StepContext::new(CogAddr::new("cog://a/b"), 4, 100, 99, BTreeMap::new());
    let mut c2 = StepContext::new(CogAddr::new("cog://a/b"), 4, 999, 99, BTreeMap::new());
    assert_eq!(
        c1.next_deterministic_id("act"),
        c2.next_deterministic_id("act")
    );
    assert_ne!(
        c1.next_deterministic_id("act"),
        c1.next_deterministic_id("act")
    );

    assert!(CodeTreeHash::parse("f".repeat(64)).is_ok());
    assert!(CodeTreeHash::parse("f".repeat(40)).is_err());
    assert!(CodeTreeHash::parse("F".repeat(64)).is_err());

    let mut u = Usage {
        tokens_in: 1000,
        cached_tokens_in: 800,
        tokens_out: 200,
        micro_usd: Some(900),
        active_work_ms: 400,
        provenance: SpendProvenance::ProvenComplete {
            gateway_receipts: 1,
        },
    };
    assert!((u.cache_hit_ratio() - 0.80).abs() < 1e-6);
    u.accumulate(&Usage {
        tokens_in: 100,
        cached_tokens_in: 0,
        tokens_out: 50,
        micro_usd: None,
        active_work_ms: 50,
        provenance: SpendProvenance::IncompleteUnknown {
            reason: "unmetered".into(),
        },
    });
    assert_eq!(u.micro_usd, None);
    assert!(!u.provenance.is_proven_complete());

    let r0 = CodeTreeHash::from_bytes_sha256(b"rev0");
    let r1 = CodeTreeHash::from_bytes_sha256(b"rev1");
    let mut cell = ManagedCell::new(
        CogAddr::new("cog://lane/kv"),
        Manifest::minimal("kv"),
        r0.clone(),
        KvActor,
    );

    cell.step(&[Event::msg(
        "e1",
        0,
        10,
        1,
        None,
        Ok(("k1".into(), b"v1".to_vec())),
    )])
    .unwrap();
    assert_eq!(cell.read_data("k1"), Some(b"v1".as_slice()));

    // Promote -> Probation, preserve `/data`, reject stale generation, rollback to LKG
    let st = cell
        .patch(LeafPatchEnvelope {
            generation: 1,
            action: LeafPatchAction::PromoteCandidate {
                expected_base: r0.clone(),
                code_tree: r1.clone(),
            },
        })
        .unwrap();
    assert_eq!(
        st,
        RevisionState::Probation {
            active_rev: r1,
            lkg_rev: r0.clone()
        }
    );
    assert!(
        cell.patch(LeafPatchEnvelope {
            generation: 1,
            action: LeafPatchAction::ConfirmProbation {
                expected_generation: 1
            }
        })
        .is_err()
    );

    // Faulting step aborts uncommitted `/data` writes
    let fault = cell
        .step(&[Event::msg("e2", 1, 20, 2, None, Err("boom"))])
        .unwrap_err();
    assert!(fault.state.is_probation());
    assert_eq!(cell.read_data("uncommitted"), None);
    assert_eq!(cell.read_data("k1"), Some(b"v1".as_slice()));

    let rolled = cell
        .patch(LeafPatchEnvelope {
            generation: 2,
            action: LeafPatchAction::RollbackToLkg {
                expected_generation: 1,
                reason: "probation trap".into(),
            },
        })
        .unwrap();
    assert_eq!(rolled, RevisionState::Stable { active_rev: r0 });
    assert_eq!(cell.read_data("k1"), Some(b"v1".as_slice()));
}

#[derive(Clone, Debug, Default)]
struct DemoWorker {
    active_job: Option<String>,
}

impl Actor for DemoWorker {
    type In = JobIn<u32>;
    type Out = JobOut<u32>;

    fn handle(
        &mut self,
        events: &[Event<EventPayload<Self::In>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<Self::Out>, ActorException> {
        self.step_job(events, ctx)
    }
}

impl Worker<u32, u32> for DemoWorker {
    fn receive(&self, req: u32, budget: Budget) -> Result<ValidJob<u32>, RejectReason> {
        if req == 0 {
            return Err(RejectReason::InvalidRequest("zero req".into()));
        }
        Ok(ValidJob { req, budget })
    }

    fn step_job(
        &mut self,
        events: &[Event<EventPayload<JobIn<u32>>>],
        ctx: &mut StepContext,
    ) -> Result<Effects<JobOut<u32>>, ActorException> {
        let mut outs = Vec::new();
        for ev in events {
            if let EventPayload::Msg(JobIn::Submit {
                job_id,
                req,
                budget,
                ..
            }) = &ev.payload
            {
                match self.receive(*req, budget.clone()) {
                    Ok(valid) => {
                        let sid = ctx.next_deterministic_id("sess");
                        self.active_job = Some(job_id.clone());
                        outs.push(JobOut::Accepted {
                            job_id: job_id.clone(),
                            session_id: sid,
                        });
                        let (delivery, total_usage) = self
                            .ship(
                                RawDelivery {
                                    delivery: valid.req * 2,
                                    proof_valid: true,
                                },
                                Usage::zero_proven(),
                            )
                            .unwrap();
                        outs.push(JobOut::Delivered {
                            job_id: job_id.clone(),
                            delivery,
                            total_usage,
                        });
                    }
                    Err(reason) => outs.push(JobOut::Rejected {
                        job_id: job_id.clone(),
                        reason,
                    }),
                }
            }
        }
        Ok(Effects::with_outputs(outs))
    }

    fn ship(&self, raw: RawDelivery<u32>, usage: Usage) -> Result<(u32, Usage), Fault> {
        if !raw.proof_valid {
            return Err(Fault {
                code: "proof".into(),
                message: "invalid proof".into(),
                retryable: false,
            });
        }
        Ok((raw.delivery, usage))
    }
}

#[test]
fn level1_worker_driver_and_3_stage_prefix_preserving_compactor() {
    let mut driver: WorkerDriver<DemoWorker, u32, u32> = WorkerDriver::new(DemoWorker::default());
    let mut ctx = StepContext::new(CogAddr::new("cog://lane/w"), 0, 10, 7, BTreeMap::new());
    let fx = driver
        .handle(
            &[Event::msg(
                "j1",
                0,
                10,
                7,
                None,
                JobIn::Submit {
                    job_id: "job-1".into(),
                    lineage: LineageCtx::default(),
                    req: 21,
                    budget: Budget::default(),
                },
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(&fx.outputs[0], JobOut::Accepted { .. }));
    assert!(matches!(
        &fx.outputs[1],
        JobOut::Delivered { delivery: 42, .. }
    ));

    // ContextCompactor 3-stage checks
    let policy = CompactionPolicy {
        max_tool_result_chars: 100,
        medium_tool_elide_chars: 35,
        checkpoint_interval_turns: 12,
        max_context_chars: 650,
        summary_trigger_ratio: 0.80,
        protected_tail_turns: 2,
    };
    let mut cc = ContextCompactor::new(policy, "FROZEN_SPEC_HEAD");
    cc.append_tool_use("c1", "run", "{}");
    cc.ingest_tool_result("c1", "Z".repeat(220));
    assert_eq!(cc.blobs().len(), 1);

    cc.append_tool_use("c2", "cat", "{}");
    cc.ingest_tool_result("c2", "medium_output_payload_1234567890_abcdef");
    let prefix_t2 = cc.render_prompt();
    for t in 3..=6 {
        cc.append_assistant(format!("turn {t}"));
        assert!(
            cc.render_prompt().starts_with(&prefix_t2),
            "prefix mutated before checkpoint!"
        );
    }
    let before_steer = cc.render_prompt();
    cc.append_steer("KEEP_THIS_STEER_VERBATIM");
    assert!(cc.render_prompt().starts_with(&before_steer));

    for i in 7..=14 {
        cc.append_tool_use(format!("c{i}"), "grep", "{}");
        cc.ingest_tool_result(
            format!("c{i}"),
            format!("line match {i} padding_for_80_pct_window"),
        );
    }
    let final_prompt = cc.render_prompt();
    assert!(final_prompt.starts_with("[SYSTEM] FROZEN_SPEC_HEAD\n"));
    assert!(final_prompt.contains("[BATCH_SUMMARY"));
    assert!(final_prompt.contains("[STEER] KEEP_THIS_STEER_VERBATIM"));
    assert!(cc.has_intact_tool_pairs());
}

#[test]
fn level1_memory_coglet_role_visibility_duplicate_keys_and_held_out_anchors() {
    assert!(matches!(
        parse_json_rejecting_duplicate_keys(r#"{"a":1,"b":{"x":true,"x":false}}"#),
        Err(MemoryError::DuplicateJsonKey(k)) if k == "x"
    ));

    let jsonl = concat!(
        r#"{"id":"p1","lesson":"public rule","tags":["hygiene"]}"#,
        "\n",
        r#"{"id":"p2","held_out_anchor":true,"lesson":"SECRET_ANCHOR"}"#
    );
    let roles = BTreeSet::from([RoleTag::Builder, RoleTag::Judge]);
    let imported = import_pop_quiz_jsonl(jsonl, &CorpusRev("r1".into()), &roles).unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].record, "p1");

    let mut mem = MemoryCoglet::new();
    let mut ctx = StepContext::new(CogAddr::new("cog://lane/mem"), 0, 10, 1, BTreeMap::new());
    let judge_only = MemoryWrite {
        lineage: LineageCtx::default(),
        record: "judge.md".into(),
        text: "blind rubric".into(),
        tags: vec!["judge".into()],
        supersedes: None,
        scope: RecordScope::ImportedCorpus {
            rev: CorpusRev("r1".into()),
            allowed_roles: BTreeSet::from([RoleTag::Judge]),
        },
    };
    mem.handle(
        &[Event::msg(
            "boot",
            0,
            10,
            1,
            None,
            MemoryIn::BootSync {
                rev: CorpusRev("r1".into()),
                corpus_entries: vec![judge_only],
                pop_quiz_jsonl: Some(jsonl.into()),
            },
        )],
        &mut ctx,
    )
    .unwrap();

    let builder = Some(AuthenticatedSender {
        addr: CogAddr::new("cog://lane/exec/builder"),
        role: RoleTag::Builder,
        lane: None,
    });
    let denied = mem
        .handle(
            &[Event::msg(
                "q1",
                1,
                20,
                2,
                builder,
                MemoryIn::Query(MemoryQuery {
                    lineage: LineageCtx::default(),
                    query_id: "q1".into(),
                    text: "rubric".into(),
                    required_tags: vec!["judge".into()],
                    limit: 8,
                }),
            )],
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(
        &denied.outputs[0],
        MemoryOut::Rejected {
            error: MemoryError::RoleDenied { .. }
        }
    ));
}
