//! Native local consolidation loop, separate from the deterministic Wasm wake.
//! No raw private trace API: the trusted embedding supplies a pinned immutable
//! Cut only after acquiring ADR-0048 target-wide custody. Publication must run
//! inside its existing authorized transaction; labels are not permission.
use coglet_memory::{
    background::{BackgroundSleep, RunnerError},
    context::{Audience, ContextView, EphemeralLines},
    sleep::{Ask, Cut, Dependency, Error, Output, Sleep},
};

/// One target's active background runner and decaying conversation context.
/// The host calls `step` after each committed trace/memory snapshot, including
/// idle/manage steps. It never blocks the fast path on consolidation. Keep the
/// full dependency union in the sole Store, not just this in-process helper.
pub struct SleepRunner {
    background: BackgroundSleep,
    context: EphemeralLines,
}
impl SleepRunner {
    pub fn restore(step: u64, dependencies: Vec<Dependency>) -> Result<Self, Error> {
        let context = EphemeralLines::new(dependencies.clone())?;
        let baseline = Sleep::restore(step, dependencies)?;
        let background = BackgroundSleep::new(baseline).map_err(|_| Error::Invalid)?;
        Ok(Self {
            background,
            context,
        })
    }
    /// Widen historical taint before admitting newly readable context.
    pub fn add_context(
        &mut self,
        now_ms: u64,
        text: &str,
        dependencies: Vec<Dependency>,
    ) -> Result<(), Error> {
        self.context.add_dependencies(dependencies)?;
        self.context.push(now_ms, text)
    }
    pub fn context(&mut self, now_ms: u64, audience: Audience) -> Result<ContextView, Error> {
        self.context.view(now_ms, audience)
    }
    pub fn last_step(&self) -> u64 {
        self.background.last_step()
    }

    /// Poll last result, prune expired lines, and schedule the current owned Cut.
    /// Hard 200-step spacing applies even if requested every step; at 20,000 it
    /// runs without a suggestion. Busy drops this snapshot, never unread inbox
    /// messages or trace history: the next host step supplies a fresh snapshot.
    /// The publication callback must reauthorize ALL `output.account()` sources
    /// and atomically persist output + step + dependency union. A refusal keeps
    /// the old baseline and exact completed result for retry. No asks are sent to
    /// a provider or installed as policy by this component.
    pub fn step<E>(
        &mut self,
        cut: Cut,
        now_ms: u64,
        requested: bool,
        asks: Vec<Ask>,
        publish: impl FnOnce(&Output) -> Result<(), E>,
    ) -> Result<Result<bool, RunnerError>, E> {
        // Expiry is independent of whether Sleep is due/busy.
        let context = match self.context.view(now_ms, Audience::Factory) {
            Ok(view) => view,
            Err(error) => return Ok(Err(RunnerError::Sleep(error))),
        };
        let cut = match cut.with_dependencies(context.dependencies().to_vec()) {
            Ok(cut) => cut,
            Err(error) => return Ok(Err(RunnerError::Sleep(error))),
        };
        let committed = self.background.finish(publish)?;
        if committed.is_err() {
            return Ok(committed);
        }
        match self.background.submit(cut, requested, asks) {
            Ok(()) | Err(RunnerError::Busy) | Err(RunnerError::Sleep(Error::NotDue)) => {
                Ok(committed)
            }
            Err(error) => Ok(Err(error)),
        }
    }
}
