//! Source-only worker transport shared by native issuers and Factory hosts.
//! This crate has no runtime, ticket admission, build or promotion authority.
pub mod egress;
pub mod egress_proxy;
mod worker_control;
mod worker_source;

pub use worker_control::{AuroraWorker, WorkerCandidate, WorkerJob, WorkerStatus};
pub use worker_source::SignedSourceJob;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdapterError {
    /// The remote effect or its evidence is not yet known; reconcile before retry.
    Uncertain,
    Failed(String),
    /// Permanent malformed input; retrying the same request cannot succeed.
    Invalid(String),
    /// Valid input refused by current state, identity or authority.
    Conflict(String),
}
