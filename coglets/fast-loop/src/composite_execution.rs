//! Receipt-driven, opt-in sequential execution over installed skills only.
//! A Slow Loop explicitly dispatches each member; receipts never emit successors.
//! The ordinary mission step, body lease and pause fence retain all authority.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Execution {
    snapshot: skill_scope::Snapshot,
    bindings: String,
    lease: u64,
    step: u64,
    next: usize,
}
impl Execution {
    pub(super) fn valid(&self) -> bool {
        self.snapshot.outcome.as_ref().is_ok_and(|b| {
            !b.skills.is_empty()
                && b.skills.len() <= skill_scope::MAX_OUTPUT
                && self.next < b.skills.len()
        })
    }
}
impl Router {
    fn bindings(&self) -> Result<String> {
        hash(&json!(self.0.skills.iter().map(|k| json!({
            "trigger":k.trigger,"capability":k.capability,"args":k.args,
            "priority":k.priority,"preserves_cursor":k.preserves_cursor,"expected":k.expected
        })).collect::<Vec<_>>()))
    }
    fn bundle_refused<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
    ) -> Result<()> {
        self.not_entered(ctx, e, false)?;
        self.slow(ctx, s, e, "bundle_refused")?;
        self.preempt(ctx, s, e)
    }
    pub(super) fn slow_step<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        p: &Value,
    ) -> Result<()> {
        let Some(cursor) = s.cursor.as_ref() else {
            return self.slow(ctx, s, e, "stale_cursor");
        };
        // A possibly entered action is never retried or replaced by a fresh step.
        if s.flight.is_some() {
            return self.slow(ctx, s, e, "body_busy");
        }
        if p["mission"] != cursor.mission
            || p["step"].as_u64() != cursor.verified_step.checked_add(1)
            || cursor.uncertain
        {
            return self.slow(ctx, s, e, "stale_cursor");
        }
        if s.mode != Mode::Slow || p["lease"].as_u64() != Some(s.lease) {
            return self.not_entered(ctx, e, true);
        }
        if !p["bundle"].is_null() || s.composite.is_some() {
            return self.bundle_step(ctx, s, e, p);
        }
        let Some(skill) = p["skill"].as_str().and_then(|t| self.skill(t)) else {
            let key = text(p, "skill")?;
            if key.len() > 128 {
                return Err(InvalidArgument);
            }
            let identity = format!("MissingSkill:{key}");
            self.feature(ctx, s, e, identity, Failure::MissingSkill, key)?;
            self.not_entered(ctx, e, false)?;
            return self.slow(ctx, s, e, "missing_skill");
        };
        if skill.priority > 0 {
            return self.not_entered(ctx, e, false);
        }
        self.run(ctx, s, e, skill, p["step"].as_u64())
    }
    fn bundle_step<H: Host>(
        &self,
        ctx: &mut Context<'_, H>,
        s: &mut State,
        e: &Event,
        p: &Value,
    ) -> Result<()> {
        // No new event authority: only the existing authenticated Slow Loop step
        // opts in, and only a reviewed installed catalog can supply members.
        let Some(root) = p["bundle"].as_str() else {
            return self.bundle_refused(ctx, s, e);
        };
        let snapshot = skill_scope::Catalog::load(ctx)
            .ok()
            .flatten()
            .and_then(|c| {
                c.snapshot(root, &self.installed(s), Default::default())
                    .ok()
            });
        let Some(snapshot) =
            snapshot.filter(|v| v.outcome.as_ref().is_ok_and(|b| !b.skills.is_empty()))
        else {
            return self.bundle_refused(ctx, s, e);
        };
        let bindings = self.bindings()?;
        let execution = s.composite.get_or_insert_with(|| Execution {
            snapshot: snapshot.clone(),
            bindings: bindings.clone(),
            lease: s.lease,
            step: p["step"].as_u64().unwrap_or(0),
            next: 0,
        });
        if execution.snapshot != snapshot
            || execution.bindings != bindings
            || execution.lease != s.lease
            || p["step"].as_u64() != Some(execution.step)
            || p["member"].as_u64() != Some(execution.next as u64)
        {
            return self.bundle_refused(ctx, s, e);
        }
        let bundle = snapshot.outcome.as_ref().map_err(|_| InvalidArgument)?;
        let skill = self.skill(&bundle.skills[execution.next]).ok_or(Conflict)?;
        if skill.priority > 0 {
            return self.bundle_refused(ctx, s, e);
        }
        let version = s
            .safety
            .config
            .as_ref()
            .and_then(|c| c.skills.get(&skill.trigger))
            .ok_or(Conflict)?
            .version;
        let mut cause = e.clone();
        cause
            .payload
            .insert("version".into(), Cbor::Integer(version.into()));
        self.run(ctx, s, &cause, skill, p["step"].as_u64())?;
        if s.flight.is_none() {
            // A safety/run refusal is terminal, not an implicit retry token.
            self.preempt(ctx, s, e)?;
        }
        Ok(())
    }
    pub(super) fn bundle_receipt(s: &mut State, f: &Flight, success: bool) -> Result<()> {
        let Some(execution) = s.composite.as_mut() else {
            return Ok(());
        };
        if !success
            || s.mode != Mode::Slow
            || execution.lease != s.lease
            || f.step != Some(execution.step)
        {
            s.composite = None;
            return Ok(());
        }
        execution.next += 1;
        execution.step = execution.step.checked_add(1).ok_or(ResourceExhausted)?;
        if execution.next
            == execution
                .snapshot
                .outcome
                .as_ref()
                .map_err(|_| InvalidArgument)?
                .skills
                .len()
        {
            s.composite = None;
        }
        Ok(())
    }
}
