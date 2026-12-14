//! Shared stateless helpers; policy and persistence remain with callers.
pub mod hash;
#[cfg(feature = "http-tls")]
pub mod http;
#[cfg(feature = "sqlite")]
pub mod sqlite;
