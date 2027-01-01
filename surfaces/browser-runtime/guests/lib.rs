//! Demo coglets. Each feature builds one of them, because a coglet is a module
//! with one entry point.
#[cfg(feature = "babybear")]
#[cfg_attr(feature = "audit_observer", allow(dead_code))]
mod babybear;
#[cfg(feature = "chat")]
mod chat;
#[cfg(feature = "cogent")]
mod cogent;
#[cfg(feature = "counter")]
mod counter;
#[cfg(any(feature = "babybear", feature = "cogent"))]
#[cfg_attr(feature = "audit_observer", allow(dead_code))]
mod talk;

use coglet_guest_rust::{Action, Context, Event, Host, HostError};
use serde_json::Value;

/// This coglet's manifest. Its id differs per launch, so no guest can hold it.
fn manifest<H: Host>(ctx: &mut Context<'_, H>) -> Result<Value, HostError> {
    let bytes = ctx.read_file("/code/manifest.json")?;
    serde_json::from_slice(&bytes.unwrap_or_default()).map_err(|_| HostError::InvalidArgument)
}

// What became of an action is in the inbox, which can grow for as long as the coglet runs. A
// step may move only so many bytes, so `inbox` reads from the last row that was read, not the
// whole file.
//
// This takes as many lines as what was here before: the line numbers of `act` below are in the
// Wasm of other coglets, and an extension runs a face only if it is the one that it brought.
#[cfg(any(feature = "babybear", feature = "chat", feature = "cogent"))]
mod inbox;

/// Ask for `capability` because of `cause`. Returns the action's id.
fn act<H: Host>(
    ctx: &mut Context<'_, H>,
    manifest: &Value,
    capability: &str,
    args: Value,
    cause: &Event,
) -> Result<String, HostError> {
    let id = ctx.next_id()?;
    ctx.emit(&Action {
        id: id.clone(),
        coglet: manifest["id"].as_str().unwrap_or_default().into(),
        capability: capability.into(),
        args: serde_json::from_value(args).map_err(|_| HostError::InvalidArgument)?,
        deadline: ctx
            .logical_time
            .checked_add(30_000_000)
            .ok_or(HostError::InvalidArgument)?,
        correlation_id: cause.correlation_id.clone(),
    })?;
    Ok(id)
}

// Here, so that the lines above keep their numbers.
#[cfg(all(test, any(feature = "babybear", feature = "cogent")))]
mod apps_tests;
#[cfg(feature = "cogent")]
mod form_details;
#[cfg(feature = "cogent")]
mod helpers;
#[cfg(all(test, any(feature = "babybear", feature = "chat")))]
mod long_inbox_tests;
#[cfg(all(test, any(feature = "babybear", feature = "cogent")))]
mod picture_tests;
#[cfg(feature = "cogent")]
mod primer;

#[cfg(feature = "cogent")]
mod apps;
#[cfg(feature = "cogent")]
mod attached_stores;
#[cfg(feature = "cogent")]
mod store_search;

#[cfg(any(feature = "babybear", feature = "cogent"))]
mod avatar_chat;

#[cfg(feature = "page_bridge")]
mod page_bridge;
#[cfg(feature = "cogent")]
mod settings;

#[cfg(feature = "cogent")]
mod audit;

#[cfg(any(feature = "babybear", feature = "cogent"))]
mod audit_report;
#[cfg(feature = "babybear")]
mod face_audit;

#[cfg(feature = "audit_observer")]
mod audit_observer;
#[cfg(all(test, feature = "audit_observer"))]
mod stored_audit_tests;

#[cfg(feature = "cogent")]
mod planner;
#[cfg(all(test, feature = "cogent"))]
mod planner_tests;
