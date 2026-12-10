//! Client-local TLS and transport policy for the source-only worker transport.
use crate::AdapterError;
use reqwest::{blocking::Client, redirect::Policy};
use std::time::Duration;

pub(crate) fn http_client() -> Result<Client, AdapterError> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let failed = |note: &str| AdapterError::Failed(note.into());
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| failed("TLS protocol initialization"))?
    .with_platform_verifier()
    .map_err(|_| failed("TLS platform verifier initialization"))?
    .with_no_client_auth();
    Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(Duration::from_secs(10))
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| failed("HTTP client initialization"))
}
