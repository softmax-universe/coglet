//! Client-local TLS and transport policy for the source-only worker transport.
use crate::AdapterError;
use reqwest::blocking::Client;

pub(crate) fn http_client() -> Result<Client, AdapterError> {
    coglet_common::http::http_client().map_err(|note| AdapterError::Failed(note.into()))
}
