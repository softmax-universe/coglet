# Realtime token broker backend

`RealtimeSettings` may select the existing AWS backend or the optional host-only
`broker` backend. Existing AWS configuration remains compatible. This changes
host provisioning, not Router 2.2 or the app's `hub.realtime_token` request.

## Required invariants

- Authenticate the original peer and exact live grant before secret acquisition.
  Keep route serialization before the fresh `SecretAccess` boundary; release
  revocation custody before provider HTTP and recheck before publication.
- Keep provider backing keys on the router host. Never copy vended keys into
  app resources, runtime state, Actions secrets, third-party services or logs.
  Only the provider's short-lived client token crosses to the authorized app.
- Do not vend on startup or cache keys. Broker scope/environment bindings are
  closed to OpenAI Realtime (`openai.inference` or `user/openai-bb-phone` /
  `OPENAI_API_KEY`) and Gemini Live (`gemini.inference` / `GEMINI_API_KEY`). The
  request selects only a route.
- Keep broker acquisition bounded (1–10 seconds, 16 KiB output), suppress stderr,
  return fixed errors and clean up the child process group. The broker child's
  stdout is private socket IPC, not the hub's journal/stdout.
- Preserve the normal service deployment owner's custody. No automatic broker
  enrollment, sudo-policy expansion or fallback to a different principal occurs.

## Suggested mechanism

After the approved service identity has a supported broker client, configure an
absolute trusted broker executable and absolute trusted Python executable. They
must be executable by that identity and protected against untrusted modification.
The broker must emit only the injected child value on stdout. Approval polling,
errors and logging must not turn into credential data; failures are unavailable.

For example, this is the `realtime` portion of the trusted host config, not an
app resource or a command to overwrite an existing host policy:

```json
{
  "broker": {
    "executable": "/usr/local/bin/token-broker",
    "python_executable": "/usr/bin/python3",
    "timeout_secs": 5,
    "secrets": {
      "openai-key": "openai_realtime",
      "gemini-key": "gemini_live"
    }
  },
  "routes": [
    {
      "route": "openai_realtime",
      "endpoint": "https://api.openai.com/v1/realtime/client_secrets",
      "model": "gpt-realtime",
      "secret_name": "openai-key",
      "ttl_secs": 300
    },
    {
      "route": "gemini_live",
      "endpoint": "https://generativelanguage.googleapis.com/v1alpha/auth_tokens",
      "model": "gemini-live-2.5-flash-preview",
      "secret_name": "gemini-key",
      "ttl_secs": 300
    }
  ]
}
```

The host-only secret selector `openai_realtime` retains scope `openai.inference`.
Use `openai_bb_phone` to select scope `user/openai-bb-phone`, matching the Mac
app's `app_presence.openai_scope`. Both selectors serve the `openai_realtime`
route and inject `OPENAI_API_KEY`; neither changes the server broker bridge or
falls back between scopes.

A route with `"intent": "transcription"` can also set `"language"`, such as `en-US`.
Without it the provider guesses the language of each utterance, and short or noisy
audio can be transcribed in the wrong one. `app_presence.language` takes the same
form and sets the language of Babybear's replies. The Mac app fills in both from
the first preferred language in System Settings.

Models/endpoints remain reviewed host policy, not a promise of provider account
availability. Mixed AWS/broker identities and cross-provider secret bindings fail
startup. A bare subscription/text balancer is not a Realtime client-token mint
endpoint; do not silently send these backing keys to it.

Deploy only a reviewed, merged router release via the normal service release
path. Before live readiness, independently establish service broker enrollment,
provider account/model availability, device enrollment and exact
`hub.realtime_token` grant, then read both provider states back from the installed
app. Passing fixture tests alone does not establish that deployment or S1 audio.

## Verification

- `cargo test --locked -p coglet-hub --lib realtime::` exercises private broker
  capture, closed scope bindings, no startup vending/cache, bounded failure and
  descendant-held pipe handling, denied guard/no launch and custody release
  before loopback provider HTTP.
- `cargo test --test integration --locked -p coglet-hub ` includes -- realtime_token::
  `broker_host_backend_preserves_kernel_grants_and_secret_redaction`, joining the
  broker backend to the real kernel grant gate and checking durable storage;
  existing regressions retain deadline, revocation and publication custody.

These tests use explicit non-production canaries; they do not vend real keys.
