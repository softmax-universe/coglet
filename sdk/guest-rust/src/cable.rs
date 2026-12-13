//! Guest-side cable registration and Erlang-style destructuring/structuring helpers.

use crate::{Context, Host, HostError};
pub use coglet_types::cable::{
    CABLE_ROUTES_PATH, CableRouteTable, CableValue, FieldClause, HUB_REGISTRATION_PATH,
    HubRegistration, LiteralGuard, MAX_CONFIG_BYTES, MailBindings, MailPattern, MailTarget,
    PathSegment, RouteRule, WireType, format_structured_path,
};

/// Stage an updated internal [`CableRouteTable`] in the supervisor's transactional `/data` overlay.
///
/// Because `/data` commits atomically with the guest step, an aborted step rolls back
/// any staged routing table update automatically.
pub fn stage_routing_table<H: Host>(
    ctx: &mut Context<'_, H>,
    table: &CableRouteTable,
) -> Result<(), HostError> {
    let bytes = table.to_json_bytes().map_err(HostError::Encoding)?;
    ctx.write_file(CABLE_ROUTES_PATH, &bytes)
}

/// Read the supervisor's currently staged [`CableRouteTable`], returning the startup
/// default (`* -> Supervisor`) when none has been written yet.
pub fn load_routing_table<H: Host>(ctx: &mut Context<'_, H>) -> Result<CableRouteTable, HostError> {
    match ctx.read_file(CABLE_ROUTES_PATH)? {
        Some(bytes) => CableRouteTable::from_json_bytes(&bytes).map_err(HostError::Encoding),
        None => Ok(CableRouteTable::default_supervisor()),
    }
}

/// Stage the Coglet's [`HubRegistration`] in the supervisor's transactional `/data` overlay.
pub fn stage_hub_registration<H: Host>(
    ctx: &mut Context<'_, H>,
    registration: &HubRegistration,
) -> Result<(), HostError> {
    let bytes = registration.to_json_bytes().map_err(HostError::Encoding)?;
    ctx.write_file(HUB_REGISTRATION_PATH, &bytes)
}

/// Read the supervisor's currently staged [`HubRegistration`], if any.
pub fn load_hub_registration<H: Host>(
    ctx: &mut Context<'_, H>,
) -> Result<Option<HubRegistration>, HostError> {
    match ctx.read_file(HUB_REGISTRATION_PATH)? {
        Some(bytes) => HubRegistration::from_json_bytes(&bytes)
            .map(Some)
            .map_err(HostError::Encoding),
        None => Ok(None),
    }
}
