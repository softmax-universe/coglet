//! Coglet types. A type is a message contract, never a piece of code: any code
//! that keeps the contract can replace the code behind a running coglet.
//!
//! * [`contract`]: the leaf contracts (Router, Interface, Worker, Store, Judge,
//!   Aggregator, Inbox), and the exceptions that any of them may raise to its supervisor.
//! * [`step`]: the base every coglet here is written against: saved state, one
//!   input at a time, and effects that commit together with the state.
//! * [`forecast`]: what a coglet expects, and how surprised it was by what came.
//! * [`panel`]: what a coglet shows of itself to people and agents who look at it.
//! * [`manage`]: what an owner can ask its host to do to another coglet.
//! * [`group`]: Group of T, which speaks T's messages and keeps its members alive.
//! * [`optimizer`]: Optimizer of T, which speaks T's messages and replaces the code
//!   behind them when other code proves better.
//!
//! Everything that decides (routing, restart, rollback, retry) is guest code or
//! a file in the coglet's code tree, so an owner can change it while it runs.
pub mod contract;
pub mod forecast;
pub mod group;
pub mod inbox;
pub mod manage;
pub mod optimizer;
pub mod panel;
pub mod step;

pub use contract::{Contract, Failure, Outcome};
pub use panel::Panel;
pub use step::{Coglet, Cx, Files, Input, Message, Split, run, run_split};
