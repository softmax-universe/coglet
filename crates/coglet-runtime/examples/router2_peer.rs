//! Real router2 fixture peer. Select a scenario family with the first argument.
//! Native scenario families require `--features native-engine`.
type Error = Box<dyn std::error::Error + Send + Sync>;
#[cfg(feature = "native-engine")]
#[path = "support/router2_action.rs"]
mod action;
#[cfg(feature = "native-engine")]
#[path = "support/router2_atomicity.rs"]
mod atomicity;
#[path = "../../coglet-mock/examples/support/router2_backend.rs"]
pub mod backend;
#[cfg(feature = "native-engine")]
#[path = "support/router2_boundary.rs"]
mod boundary;
#[cfg(feature = "native-engine")]
#[path = "support/router2_caps.rs"]
mod caps;
#[path = "support/router2_installed.rs"]
mod installed;
#[path = "support/router2_manage.rs"]
mod manage;
#[cfg(feature = "native-engine")]
#[path = "support/router2_native.rs"]
mod native;
#[path = "support/router2_patch.rs"]
mod patch;
#[path = "support/router2_common.rs"]
mod router2_common;
#[path = "support/router2_tail.rs"]
mod tail;

const MODES: &[&str] = &[
    "installed",
    "patch",
    "tail",
    "manage",
    "action",
    "caps",
    "boundary",
    "atomicity",
    "native",
];

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or(
        "usage: router2_peer <installed|patch|tail|manage|action|caps|boundary|atomicity|native>",
    )?;
    if args.next().is_some() {
        return Err("expected exactly one router2_peer subcommand".into());
    }
    dispatch(&mode).await
}

async fn dispatch(mode: &str) -> Result<(), Error> {
    match mode {
        "installed" => installed::run().await,
        "patch" => patch::run().await,
        "tail" => tail::run().await,
        "manage" => manage::run().await,
        #[cfg(feature = "native-engine")]
        "action" => action::run().await,
        #[cfg(feature = "native-engine")]
        "caps" => caps::run().await,
        #[cfg(feature = "native-engine")]
        "boundary" => boundary::run().await,
        #[cfg(feature = "native-engine")]
        "atomicity" => atomicity::run().await,
        #[cfg(feature = "native-engine")]
        "native" => native::run().await,
        #[cfg(not(feature = "native-engine"))]
        "action" | "caps" | "boundary" | "atomicity" | "native" => {
            Err("this subcommand requires --features native-engine".into())
        }
        _ => Err(format!(
            "unknown router2_peer subcommand {mode:?}; expected one of {}",
            MODES.join(", ")
        )
        .into()),
    }
}
const NOW: u64 = 1_800_000_000;
use backend::Backend;
#[cfg(feature = "native-engine")]
#[allow(dead_code)]
#[path = "support/router2_boundary_oracle.rs"]
pub(crate) mod boundary_oracle;
#[path = "support/router2_handler_trace.rs"]
mod handler_trace;
#[cfg(feature = "native-engine")]
#[allow(dead_code)]
#[path = "support/router2_native_oracle.rs"]
pub(crate) mod native_oracle;
#[path = "support/router2_sender.rs"]
mod sender;
#[path = "support/router2_sender_oracle.rs"]
mod sender_oracle;
#[path = "../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;
