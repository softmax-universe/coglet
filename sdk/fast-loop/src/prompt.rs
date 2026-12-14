//! Deterministic split prompts for slow-path planning.
//!
//! Keep this layout fixed for a controller kind. Callers bound all input sizes and
//! validate replies against their own kit; this helper neither grants verbs nor
//! validates a model's output.
use serde::Serialize;
use serde_json::{Map, Value};

/// Stable, caller-supplied context. Kit order is significant and preserved, not sorted.
/// Identity is a standing role/persona, never a per-tick observation or request ID.
#[derive(Debug, Clone, Serialize)]
pub struct StablePrompt<'a> {
    pub identity: &'a str,
    pub instructions: &'a str,
    pub kit: &'a [&'a str],
    /// One fixed schema for all instances of this controller kind.
    pub reply_schema: &'a Value,
}

/// Volatile context, serialized only into the user tail.
#[derive(Debug, Clone, Serialize)]
pub struct PromptTail<'a> {
    pub observations: &'a Value,
    pub events: &'a Value,
    pub goals: &'a Value,
    pub program: &'a Value,
}

impl StablePrompt<'_> {
    /// Inject version-aged policy advice into the volatile tail, keeping the
    /// cacheable system prefix unchanged. Return exclusions to the caller for
    /// its Factory request; exclusions must not masquerade as planner advice.
    pub fn build_with_advice(
        &self,
        tail: &PromptTail<'_>,
        advice: &crate::advice::Advice,
        statements: &[String],
        set_aside: &[String],
    ) -> Result<(Map<String, Value>, crate::advice::AdviceReport), serde_json::Error> {
        let report = advice.report(statements, set_aside);
        let mut input = self.build(tail)?;
        let mut user = serde_json::to_value(tail)?;
        user["for_logos"] = serde_json::to_value(&report.shown)?;
        input.insert("user".into(), Value::String(serde_json::to_string(&user)?));
        Ok((input, report))
    }

    /// Build the gateway's existing `system` / `user` string input shape.
    /// Struct declaration order, JSON escaping and the supplied kit order define
    /// the exact UTF-8 bytes. No clock, random ID, or ambient state is consulted.
    pub fn build(&self, tail: &PromptTail<'_>) -> Result<Map<String, Value>, serde_json::Error> {
        Ok(Map::from_iter([
            ("system".into(), Value::String(serde_json::to_string(self)?)),
            ("user".into(), Value::String(serde_json::to_string(tail)?)),
        ]))
    }
}
