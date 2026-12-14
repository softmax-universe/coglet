//! Deterministic protocol mocks; not production device/provider adapters.
pub mod engine;
#[path = "../../common/hash.rs"]
pub mod hash;
pub mod hub;
pub mod lifecycle;
pub mod llm;
pub mod manage;
#[path = "../../common/sqlite.rs"]
pub mod sqlite;
pub mod surface;
