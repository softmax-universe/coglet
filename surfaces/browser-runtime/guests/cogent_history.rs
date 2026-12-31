//! Persist history without changing it while memory is paused.
use super::*;

/// Preserve existing history while paused, but still settle waiting actions and tasks.
/// The stored Talk shape is unchanged, so preceding guests can read it.
pub(super) fn keep<H: Host>(ctx: &mut Context<'_, H>, talk: &Talk) -> Result<(), HostError> {
    if crate::settings::read(ctx)?.memory_paused {
        let mut saved = talk.clone();
        let old: Talk = read(ctx)?;
        saved.past = old.past;
        saved.store_past = old.store_past;
        saved.told = old.told;
        crate::talk::keep(ctx, &saved)
    } else {
        crate::talk::keep(ctx, talk)
    }
}

/// What became of an action, if the conversation waits for it: whom to answer, and what.
