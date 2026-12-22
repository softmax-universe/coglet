//! Group of T with the default policy. `/code/contract.json` says what T is and
//! `/code/group.json` names the members, so one binary serves every type.
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};
use coglet_kinds::group::{Group, Simple};

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    coglet_kinds::run::<Group<Simple>, H>(ctx, events)
}
