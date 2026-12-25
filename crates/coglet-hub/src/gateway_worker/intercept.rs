//! Opt-in intercept pipeline in front of the gateway worker's provider dispatch.
//! It can only refuse a call: an allowed call still passes every authority fence.
use coglet_llm::{Call, Completion, Ledger, sqlite};
use coglet_runtime::intercept::{
    self as pipeline, Boundary, BudgetInterceptor, Decision, DenyKind, InterceptMode, Pipeline,
    SystemClock, TraceRecord, TraceSink,
};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Ceiling on spend, in the gateway ledger's micro-units. While the worker
    /// runs, each allowed dispatch is charged its full route ceiling. A restart
    /// starts from this value less the ledger's actual spend and open
    /// reservations, so it caps spend, not the number of calls.
    pub budget: u64,
    /// Record refusals as `would_deny` and let the call proceed.
    #[serde(default)]
    pub observe: bool,
}

/// Append-only decision records beside the gateway ledger. A record holds the
/// payload digest, never the prompt or a key.
struct Trace(rusqlite::Connection);
impl Trace {
    fn open(path: &Path) -> rusqlite::Result<Self> {
        let sql = rusqlite::Connection::open(path)?;
        sqlite::busy_timeout(&sql, Duration::from_secs(5))?;
        sqlite::wal_full(&sql)?;
        sql.execute_batch(
            "CREATE TABLE IF NOT EXISTS gateway_intercept_trace (ordinal INTEGER PRIMARY KEY AUTOINCREMENT, record TEXT NOT NULL);
            CREATE TRIGGER IF NOT EXISTS gateway_intercept_no_update BEFORE UPDATE ON gateway_intercept_trace BEGIN SELECT RAISE(ABORT,'immutable intercept trace'); END;
            CREATE TRIGGER IF NOT EXISTS gateway_intercept_no_delete BEFORE DELETE ON gateway_intercept_trace BEGIN SELECT RAISE(ABORT,'immutable intercept trace'); END;",
        )?;
        Ok(Self(sql))
    }
}
impl TraceSink for Trace {
    fn record(&mut self, record: TraceRecord) -> Result<(), String> {
        self.0
            .execute(
                "INSERT INTO gateway_intercept_trace(record) VALUES(?1)",
                [record.to_value().to_string()],
            )
            .map(drop)
            .map_err(|_| "intercept trace storage".into())
    }
}

pub(super) struct Gate(Pipeline<Trace>);
impl Gate {
    pub(super) fn open(
        path: &Path,
        coglet: &str,
        settings: Settings,
        ledger: &Ledger,
    ) -> Result<Self, String> {
        let trace = Trace::open(path).map_err(|_| "gateway intercept storage")?;
        let mut pipeline = Pipeline::with_parts(trace, Arc::new(SystemClock::new()), 1_000);
        let exposure = u64::try_from(ledger.spent.saturating_add(ledger.reserved))
            .map_err(|_| "gateway intercept ledger")?;
        let mode = if settings.observe {
            InterceptMode::Observe
        } else {
            InterceptMode::Enforce
        };
        pipeline.push_with_mode(
            BudgetInterceptor::new([(coglet.to_owned(), settings.budget.saturating_sub(exposure))]),
            mode,
        )?;
        Ok(Self(pipeline))
    }

    /// `Some` is a definitive zero-cost refusal: nothing was sent, so the
    /// ledger releases the reservation and the coglet gets a failed reply.
    pub(super) fn refusal(&mut self, call: &Call) -> Result<Option<Completion>, String> {
        let id = call.request["id"]
            .as_str()
            .ok_or("missing request identity")?;
        let mut intercepted = pipeline::Call::llm_complete(
            &call.coglet,
            call.request["model"].as_str().unwrap_or_default(),
            u64::try_from(call.ceiling).map_err(|_| "gateway intercept ceiling")?,
            &call.request["input"],
        );
        // The budget covers both capabilities, so `llm.chat` cannot bypass it.
        if call.request["capability"] == "llm.chat" {
            intercepted.boundary = Boundary::LlmChat;
        }
        Ok(match self.0.evaluate(&intercepted) {
            Decision::Allow => None,
            Decision::Deny(denial) => {
                let code = if denial.kind == DenyKind::Policy {
                    "resource_exhausted"
                } else {
                    "unavailable"
                };
                Some(coglet_llm::failure(
                    id,
                    code,
                    "refused by gateway intercept",
                    0,
                ))
            }
        })
    }
}
