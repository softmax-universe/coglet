//! Coglet types. A type is a message contract, never a piece of code: any code
//! that keeps the contract can replace the code behind a running coglet.
//!
//! * [`contract`]: the six leaf contracts (Router, Interface, Worker, Store, Judge,
//!   Aggregator).
//! * [`step`]: the base every coglet here is written against: saved state, one
//!   input at a time, and effects that commit together with the state.
//! * [`manage`]: what an owner can ask its host to do to another coglet.
//!
//! Everything that decides (routing, restart, rollback, retry) belongs in guest
//! code or in a file of its code tree, so an owner can change it while it runs.
pub mod contract;
pub mod manage;
pub mod step;

pub use contract::{Contract, Failure, Outcome};
pub use step::{Coglet, Cx, Input, Message, run};
