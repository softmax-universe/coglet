//! Optimizer of T with the default policy. `/code/contract.json` says what T is and
//! `/code/optimizer.json` names the child, so one binary serves every type.
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_kinds::optimizer::{Optimizer, Standard};

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    coglet_kinds::run::<Optimizer<Standard>, H>(ctx, events)
}
