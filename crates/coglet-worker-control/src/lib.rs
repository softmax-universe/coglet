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
    Uncertain,
    Failed(String),
    Conflict(String),
}
