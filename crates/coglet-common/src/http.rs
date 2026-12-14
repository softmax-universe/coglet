//! Client-local native TLS; no redirects or implicit retries.
use reqwest::{blocking::Client, redirect::Policy};
use std::time::Duration;

pub fn http_client() -> Result<Client, &'static str> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| "TLS protocol initialization")?
    .with_platform_verifier()
    .map_err(|_| "TLS platform verifier initialization")?
    .with_no_client_auth();
    Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(Duration::from_secs(10))
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| "HTTP client initialization")
}
