//! Stored audit-only entry point. Admission belongs to the authenticated host.
//! Never run Babybear's conversation, page, helper or model paths here.
use coglet_guest_rust::{Context, Event, Host, HostError, coglet};

#[coglet]
pub fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let manifest = crate::manifest(ctx)?;
    for event in events {
        crate::face_audit::heard_stored(ctx, &manifest, event)?;
        let waiting = crate::face_audit::waiting(ctx)?;
        for outcome in crate::inbox::news(ctx, &waiting)? {
            crate::face_audit::settled(ctx, &manifest, &outcome, event)?;
        }
    }
    Ok(())
}
