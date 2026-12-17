//! Deterministic protocol mocks; not production device/provider adapters.
pub mod engine;
pub use coglet_common::hash;
pub mod hub;
pub mod lifecycle;
pub mod llm;
pub mod manage;
#[cfg(feature = "test-controls")]
pub mod router2_backend;
pub use coglet_common::sqlite;
pub mod surface;
