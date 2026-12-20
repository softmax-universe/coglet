//! Validation and application of bounded Factory decisions.
use super::*;

pub(super) fn release_capacity<H: DbHost>(
    repo: &mut Repository<'_, H>,
    task: &mut Object,
    at: u64,
) -> Result<()> {
    let mut data: serde_json::Value = parse(&task.data_json)?;
    if data.get("capacity_reserved").and_then(|v| v.as_bool()) == Some(true) {
        let mut policy = get(repo, "factory-policy")?;
        let mut config: Policy = parse(&policy.data_json)?;
        config.available_workers = config.available_workers.checked_add(1).ok_or_else(bad)?;
        policy.data_json = json(&config)?;
        policy.updated_at = at;
        repo.update_object(&policy).map_err(db)?;
        data["capacity_reserved"] = false.into();
        task.data_json = json(&data)?;
    }
    Ok(())
}
pub(in super::super) fn valid_id(key: &str) -> bool {
    key.len() == 32
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(in super::super) fn description(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 1024
}
// A goal cancellation leaves its leased task nonterminal until the adapter
// proves an outcome. Its durable marker nevertheless forbids new deliberation;
// do not confuse retained execution capacity with permission to plan more work.
pub(super) fn decision_live(c: &DecisionContext) -> bool {
    !matches!(
        c.subject.status.as_str(),
        "cancelled" | "completed" | "exhausted"
    ) && c
        .subject
        .data
        .get("cancel_requested")
        .and_then(|v| v.as_bool())
        != Some(true)
}

pub(super) fn validate<H: DbHost>(
    repo: &mut Repository<'_, H>,
    c: &DecisionContext,
    p: &Proposal,
    at: u64,
) -> Result<()> {
    if p.operations.is_empty() || p.operations.len() > MAX_OPS || !decision_live(c) {
        return Err(bad());
    }
    if p.operations
        .iter()
        .any(|op| matches!(op, Decision::Learn { .. }))
        && p.operations.len() != 1
    {
        return Err(bad());
    }
    if let Some(Decision::Experiment { task_id, .. }) = p.operations.first() {
        if p.operations.len() > 2
            || (p.operations.len() == 2
                && !matches!(&p.operations[1],Decision::Dispatch{task_id:t} if t==task_id))
        {
            return Err(bad());
        }
    } else if p
        .operations
        .iter()
        .any(|op| matches!(op, Decision::Experiment { .. }))
    {
        return Err(bad());
    }
    if c.subject.id == "factory-ticket-authority"
        || super::super::spawn::protected(&c.subject.id, &c.subject.object_type)
    {
        return Err(bad());
    }
    // Closed research payloads and immutable attestations cannot acquire generic
    // annotations. Only LEARN may act on an evaluated experiment.
    if matches!(
        c.subject.object_type.as_str(),
        "experiment" | "evidence" | "knowledge" | "factory_ticket" | "factory_ticket_receipt"
    ) && (c.subject.object_type != "experiment"
        || c.subject.status != "evaluated"
        || !p
            .operations
            .iter()
            .all(|op| matches!(op, Decision::Learn { .. })))
    {
        return Err(bad());
    }
    let mut ids = BTreeSet::new();
    let mut created_tasks = BTreeSet::new();
    let mut dispatches = 0;
    let mut mutations = 0;
    // Goal work is admitted only by the ranked, revision-fenced review path.
    // Allow model goal creation/prioritization/deferral, but never a parallel
    // decomposition/dispatch path that bypasses goal accounting and ordering.
    let goal_owned = c.subject.object_type == "goal"
        || c.subject
            .data
            .get("goal_id")
            .and_then(|v| v.as_str())
            .is_some();
    for op in &p.operations {
        if goal_owned
            && matches!(
                op,
                Decision::Decompose { .. }
                    | Decision::Investigate { .. }
                    | Decision::Experiment { .. }
                    | Decision::Dispatch { .. }
            )
        {
            return Err(bad());
        }
        let mut fresh = Vec::new();
        match op {
            Decision::Learn { knowledge_id } => {
                super::super::research::validate_learning(repo, &c.subject.id)?;
                fresh.push(knowledge_id);
            }
            Decision::Experiment {
                experiment_id,
                task_id,
                hypothesis_id,
                plan,
            } => {
                super::super::research::validate_experiment(
                    repo,
                    &c.subject.id,
                    hypothesis_id,
                    plan,
                )?;
                fresh.extend([experiment_id, task_id]);
                created_tasks.insert(task_id.clone());
            }
            Decision::CreateGoal {
                id,
                description: d,
                priority,
                budget,
            } => {
                if !description(d) || *priority > c.policy.max_priority || *budget == 0 {
                    return Err(bad());
                }
                fresh.push(id);
            }
            Decision::Decompose {
                task_id,
                description: d,
            } => {
                if !description(d) {
                    return Err(bad());
                }
                fresh.push(task_id);
                created_tasks.insert(task_id.clone());
            }
            Decision::Investigate {
                task_id,
                hypothesis_id,
                description: d,
            } => {
                if c.subject.status != "failed" || !description(d) {
                    return Err(bad());
                }
                fresh.extend([task_id, hypothesis_id]);
                created_tasks.insert(task_id.clone());
            }
            Decision::Dispatch { task_id } => {
                dispatches += 1;
                if !created_tasks.contains(task_id) {
                    // Only the subject, never an arbitrary unselected task.
                    if task_id != &c.subject.id
                        || c.subject.object_type != "task"
                        || c.subject.status != "pending"
                    {
                        return Err(bad());
                    }
                }
                if c.related
                    .iter()
                    .any(|r| r.object_type == "task" && r.status != "completed")
                {
                    return Err(bad());
                }
            }
            Decision::Prioritize { priority } => {
                mutations += 1;
                if *priority > c.policy.max_priority {
                    return Err(bad());
                }
            }
            Decision::Evaluate { conclusion } | Decision::Replan { reason: conclusion } => {
                mutations += 1;
                if !description(conclusion) {
                    return Err(bad());
                }
            }
            Decision::Defer { until } => {
                mutations += 1;
                // Same rule as the authenticated command: only a goal that is
                // not yet admitted may be deferred. An active goal holds a
                // dispatched attempt; deferring it (or its leased task) would
                // let review admit a second concurrent attempt and detach the
                // first from cancellation.
                let deferrable = if c.subject.object_type == "goal" {
                    matches!(c.subject.status.as_str(), "open" | "deferred")
                } else {
                    !goal_owned
                };
                if *until <= at || !deferrable {
                    return Err(bad());
                }
            }
        }
        for key in fresh {
            if !valid_id(key)
                || !ids.insert(key.clone())
                || repo
                    .get_object(key)
                    .map_err(|e| HostError::Encoding(format!("validation DB: {e:?}")))?
                    .is_some()
            {
                return Err(bad());
            }
        }
    }
    let unique_dispatches: BTreeSet<_> = p
        .operations
        .iter()
        .filter_map(|op| {
            if let Decision::Dispatch { task_id } = op {
                Some(task_id)
            } else {
                None
            }
        })
        .collect();
    if unique_dispatches.len() != dispatches
        || mutations > 1
        || dispatches > c.policy.available_workers as usize
        || dispatches as u64 > c.policy.remaining_budget
    {
        return Err(bad());
    }
    Ok(())
}
pub(super) fn apply<H: DbHost>(
    repo: &mut Repository<'_, H>,
    c: &DecisionContext,
    p: &Proposal,
    request_id: &str,
    at: u64,
) -> Result<()> {
    let mut subject = get(repo, &c.subject.id)?;
    let mut data = c.subject.data.clone();
    for op in &p.operations {
        match op {
            Decision::Learn { knowledge_id } => {
                super::super::research::learn(repo,&c.subject.id,knowledge_id,at)?;
                subject.status="concluded".into();
            }
            Decision::Experiment { experiment_id, task_id, hypothesis_id, plan } => {
                super::super::research::create(repo,experiment_id,task_id,hypothesis_id,plan,at)?;
            }
            Decision::CreateGoal {
                id,
                description,
                priority,
                budget,
            } => {
                repo.create_object(&new_object(
                    id,
                    "goal",
                    "open",
                    json(&serde_json::json!({
                        "description":description,"priority":priority,
                        "remaining_budget":budget,"context_ids":[],
                        "origin":"model","derived_from":c.subject.id
                    }))?,
                    at,
                ))
                .map_err(db)?;
                repo.create_relation(&super::super::Relation {
                    id: self::id(&["goal-derived", id, &c.subject.id]),
                    source_id: id.clone(),
                    target_id: c.subject.id.clone(),
                    relation_type: "derived_from".into(),
                    data_json: "{}".into(),
                    version: 1,
                })
                .map_err(db)?;
            }
            Decision::Decompose {
                task_id,
                description,
            } => repo
                .create_object(&new_object(
                    task_id,
                    "task",
                    "pending",
                    json(&serde_json::json!({"description":description,"parent_id":c.subject.id,"context_ids":[]}))?,
                    at,
                ))
                .map_err(db)?,
            Decision::Investigate {
                task_id,
                hypothesis_id,
                description,
            } => {
                repo.create_object(&new_object(
                    task_id,
                    "task",
                    "pending",
                    json(&serde_json::json!({
                        "description":description,
                        "parent_id":c.subject.id,
                        "context_ids":[hypothesis_id, c.subject.id]
                    }))?,
                    at,
                ))
                .map_err(db)?;
                repo.create_object(&new_object(
                    hypothesis_id,
                    "hypothesis",
                    "open",
                    json(&serde_json::json!({
                        "description":description,
                        "task_id":task_id,
                        "failure_id":c.subject.id,
                        "trace_artifact":c.subject.data.get("trace_artifact")
                    }))?,
                    at,
                ))
                .map_err(db)?;
                super::super::research::investigation(repo,&c.subject.data,hypothesis_id)?;
            }
            Decision::Dispatch { task_id } => {
                let task = get(repo, task_id)?;
                let mut dispatch_data: serde_json::Value = parse(&task.data_json)?;
                let attempt = dispatch_data
                    .get("attempt")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or_else(bad)?;
                dispatch_data["attempt"] = attempt.into();
                dispatch_data["capacity_reserved"] = true.into();
                let research_plan = dispatch_data.get("research_plan").cloned();
                let experiment_id = dispatch_data.get("experiment_id").and_then(|v|v.as_str()).map(str::to_owned);
                if task_id == &subject.id {
                    subject.status = "dispatched".into();
                    data = dispatch_data;
                } else {
                    let mut task = task;
                    task.status = "dispatched".into();
                    task.data_json = json(&dispatch_data)?;
                    task.updated_at = at;
                    repo.update_object(&task).map_err(db)?;
                }
                let key = id(&["dispatch", task_id, &attempt.to_string()]);
                let mut payload = [("task_id".into(), coglet_types::Value::Text(task_id.clone()))].into_iter().collect::<std::collections::BTreeMap<_,_>>();
                if let Some(plan) = research_plan.as_ref() {
                    payload.insert("research_plan".into(), coglet_types::Value::Text(json(plan)?));
                    payload.insert("experiment_id".into(), coglet_types::Value::Text(experiment_id.ok_or_else(bad)?));
                }
                repo.enqueue_outbox(&coglet_types::DatabaseDbEnqueue {
                    operation: "enqueue".into(),
                    intent_id: key.clone(),
                    idempotency_key: key,
                    kind: "factory.dispatch".into(),
                    correlation_id: request_id.into(),
                    payload,
                })
                .map_err(db)?;
            }
            Decision::Prioritize { priority } => data["priority"] = (*priority).into(),
            Decision::Evaluate { conclusion } => data["evaluation"] = conclusion.as_str().into(),
            Decision::Replan { reason } => data["replan_reason"] = reason.as_str().into(),
            Decision::Defer { until } => {
                subject.status = "deferred".into();
                data["defer_until"] = (*until).into();
            }
        }
    }
    subject.data_json = json(&data)?;
    subject.updated_at = at;
    repo.update_object(&subject).map_err(db)?;
    let dispatches = p
        .operations
        .iter()
        .filter(|op| matches!(op, Decision::Dispatch { .. }))
        .count();
    if dispatches > 0 {
        let mut policy = get(repo, "factory-policy")?;
        let mut config = c.policy.clone();
        config.remaining_budget -= dispatches as u64;
        config.available_workers -= dispatches as u32;
        policy.data_json = json(&config)?;
        policy.updated_at = at;
        repo.update_object(&policy).map_err(db)?;
    }
    Ok(())
}
