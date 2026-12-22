//! Text-provider codec over the synchronous writer-gated loopback transport.
//!
//! This is a component, NOT a private provider owner or permission check. The
//! trusted embedding must reserve bounded worker capacity before preparation,
//! authenticate the exact request/configuration and durably claim its original
//! ID/full exposure in its sole Store before `dispatch`. It must supply a Gate
//! rechecking the current full dependency union, provider, Work, adapter and live
//! Session authority on every operation. Neither a prepared value nor a prior
//! readiness reply is such authority. No service wiring or private opt-in.
use super::{HttpConfig, SecretStore, decode_receipt_for, providers};
use crate::{
    Call, Completion,
    chat::{MediaResolver, NoMediaResolver},
    is_llm_capability, pool_http,
};
use std::net::SocketAddr;

/// Opaque one-shot bytes and validation policy. No Debug/Clone/secret getters.
/// Preparation can block on SecretStore; perform it outside a Store writer.
/// A failed dispatch remains uncertain and MUST NOT be prepared/resubmitted as a
/// new attempt. The caller owns durable original-ID dedup and exposure retention.
pub struct Prepared {
    request: pool_http::Request,
    config: HttpConfig,
    capability: String,
    id: String,
    secret: String,
    deadline: std::time::Instant,
}

impl Prepared {
    /// Trusted host preparation, no socket operations. Pins an owned immutable
    /// config. Uses the same provider request body and successful-receipt parser
    /// as HttpProvider; deliberately accepts only literal-loopback HTTP.
    pub fn new(
        config: HttpConfig,
        call: &Call,
        secrets: &mut impl SecretStore,
    ) -> pool_http::Result<Self> {
        Self::new_with_media(config, call, secrets, &mut NoMediaResolver)
    }

    pub fn new_with_media(
        config: HttpConfig,
        call: &Call,
        secrets: &mut impl SecretStore,
        media: &mut dyn MediaResolver,
    ) -> pool_http::Result<Self> {
        let ceiling = config
            .validate_loopback()
            .map_err(|_| pool_http::Error::InvalidRequest)?;
        let deadline = std::time::Instant::now()
            .checked_add(config.timeout)
            .ok_or(pool_http::Error::InvalidRequest)?;
        // Full ABI validation preserves uint64/correlation identity and rejects
        // unrecognized request fields before any potentially blocking secret call.
        crate::encode_json("llm-request", &call.request)
            .map_err(|_| pool_http::Error::InvalidRequest)?;
        let id = call.request["id"]
            .as_str()
            .ok_or(pool_http::Error::InvalidRequest)?
            .to_owned();
        let capability = call.request["capability"]
            .as_str()
            .ok_or(pool_http::Error::InvalidRequest)?
            .to_owned();
        let input = call.request["input"]
            .as_object()
            .ok_or(pool_http::Error::InvalidRequest)?;
        if !is_llm_capability(&capability) || call.ceiling < ceiling {
            return Err(pool_http::Error::InvalidRequest);
        }
        let body = providers::build_request_body(&config, &call.coglet, &capability, input, media)
            .map_err(|_| pool_http::Error::InvalidRequest)?;
        let (url, _) = config
            .validated()
            .map_err(|_| pool_http::Error::InvalidRequest)?;
        let host = url
            .host_str()
            .ok_or(pool_http::Error::InvalidRequest)?
            .trim_matches(['[', ']']);
        let address = SocketAddr::new(
            host.parse().map_err(|_| pool_http::Error::InvalidRequest)?,
            url.port_or_known_default()
                .ok_or(pool_http::Error::InvalidRequest)?,
        );
        let body = serde_json::to_vec(&body).map_err(|_| pool_http::Error::InvalidRequest)?;
        let secret = secrets
            .get(&config.secret_name)
            .map_err(|_| pool_http::Error::Denied)?;
        if secret.is_empty() {
            return Err(pool_http::Error::Denied);
        }
        let authentication;
        let headers = match config.api {
            super::Api::OpenAi | super::Api::OpenRouter => {
                authentication = format!("Bearer {secret}");
                vec![
                    ("Content-Type", "application/json"),
                    ("Authorization", authentication.as_str()),
                ]
            }
            super::Api::Anthropic => vec![
                ("Content-Type", "application/json"),
                ("x-api-key", secret.as_str()),
                ("anthropic-version", "2023-06-01"),
            ],
            super::Api::Gemini => vec![
                ("Content-Type", "application/json"),
                ("x-goog-api-key", secret.as_str()),
            ],
        };
        let request = pool_http::Request::post(address, url.path(), &headers, &body)?;
        Ok(Self {
            request,
            config,
            capability,
            id,
            secret,
            deadline,
        })
    }

    /// The only success return is (). The validated receipt is borrowed by the
    /// synchronous writer-owned retention callback, never returned across an
    /// async handoff. Caller retention must atomically settle original exposure,
    /// retain exact reply/custody and audit using THIS writer before success.
    /// Non-2xx responses remain uncertain; this codec does not infer zero billing
    /// from a generic HTTP rejection or synthesize a definitive failure receipt.
    pub fn dispatch<G: pool_http::Gate>(
        self,
        gate: &mut G,
        control: &pool_http::Control<'_>,
        retain: impl for<'writer> FnOnce(&mut G::Writer<'writer>, &Completion) -> pool_http::Result<()>,
    ) -> pool_http::Result<()> {
        let Self {
            request,
            config,
            capability,
            id,
            secret,
            deadline,
        } = self;
        let control = &pool_http::Control {
            deadline: control.deadline.min(deadline),
            cancelled: control.cancelled,
        };
        pool_http::exchange(request, gate, control, |writer, response| {
            if !(200..300).contains(&response.status) {
                return Err(pool_http::Error::Unsupported);
            }
            let receipt = decode_receipt_for(&config, &capability, &id, response.body, &secret)
                .map_err(|_| pool_http::Error::Unsupported)?;
            crate::encode_json("llm-reply", &receipt.reply)
                .map_err(|_| pool_http::Error::Unsupported)?;
            control.check()?;
            retain(writer, &receipt)
        })
    }
}
