# LLM gateway

## Hosts in other languages

A host that cannot link this library, such as a Python host of `coglet-seat`,
runs the gateway as a child process:

```sh
cargo build --release -p coglet-llm --bin coglet-llm-gateway
```

It reads JSON lines on stdin and writes one line for each on stdout (the
protocol is at the top of `src/stdio.rs`). The first line is the configuration:

```json
{"ledger": "models.sqlite", "budget": 5000000, "models": {"default": {
  "api": "anthropic", "endpoint": "https://api.anthropic.com/v1/messages",
  "model": "<provider model>", "secret_env": "ANTHROPIC_API_KEY",
  "max_output_tokens": 1024, "max_prompt_bytes": 100000,
  "input_micro_per_token": 3, "output_micro_per_token": 15, "timeout_ms": 60000}}}
```

Use the provider's current prices. `models` is keyed by the name a guest asks
for. `cache_write_micro_per_token`, `cache_read_micro_per_token` and
`max_tool_overhead_tokens` are optional; set the overhead when guests send
tools. `file_ref` attachments are refused. `budget` applies to each account
separately, and each call reserves its largest possible cost until the receipt
arrives. An account is a `coglet:` id the host chooses. Request ids are unique
within it, so give seats that share a package different accounts. A ledger kept
from an earlier game answers identical requests of the same account from its
recordings; use a new file for fresh calls.

Nothing is retried automatically. Asking again with the same request returns the
recorded reply, and a call that left no receipt is not sent again.

Python has a client in the
[Python SDK](../../sdk/surface-python/README.md#seats-coglets-as-players).

## Bounded WAV transcription transport

`wav_transcriber::WavTranscriber::new(WavTranscriberConfig { endpoint, model,
secret_name, max_wav_bytes, timeout }, host_secret_store)` creates a reusable
blocking client. Call `transcribe(&wav_bytes)` on a bounded blocking worker.
The trusted server supplies all configuration; never accept URLs, models or
credential selectors from a browser. Credentials use the existing `http::SecretStore`
and are resolved per call. HTTPS is required except literal loopback HTTP fixtures.

The transport sends one OpenAI-compatible multipart transcription request with
`file=audio.wav`, `model`, and `response_format=json`. It validates RIFF lengths,
chunk bounds and nonempty PCM/IEEE-float WAV data before resolving credentials.
Input is capped at 25 MiB (configurable downward), the total HTTP deadline at
60 seconds, the JSON receipt at 64 KiB and returned UTF-8 `text` at 4096 bytes.
Blank/malformed/oversized replies are refused, not truncated. Redirects, retries
and ambient proxies are disabled; errors omit URLs, secrets and provider bodies.
The host secret store must itself bound credential lookup. No logging is added.

This is transport only: the embedding host owns authorization to disclose audio,
admission, concurrency, spend and product/macOS PTT wiring. A failed request may
already have incurred spend; do not automatically retry. Offline checks:
`cargo test --locked -p coglet-llm --lib wav_transcriber` and
`cargo test --locked -p coglet-llm --test integration wav_transcriber`.

Trusted in-process outbox gateway for the frozen ABI `llm.complete` boundary in
`spec/capabilities/bindings.md`. This is **not** a new hub RPC or surface action.
Mock providers remain the default: opening a gateway performs no network I/O.
No legacy/product code was ported.

## Reusable voice conditioning and cleanup

`transcript_cleaner::VoiceContext` holds product-neutral app/goal/recent-turn,
entity and domain-term hints. `VoiceContext::prompt()` produces valid JSON capped
at 4096 UTF-8 bytes, with per-field quotas and the latest four turns, strictly for
Stage 2 (post-STT cleanup). `asr_prompt()` uses only short proper-name entities,
comma-separated and capped at 64 UTF-8 bytes; empty hints omit `prompt` entirely.
ASR prompts are preceding transcript tokens, not system instructions: never send
goals, turns, domain-term lists or the full JSON context to audio decoding.
`realtime_token::transcription_session_update(&context, Some("en"))` returns an
OpenAI GA `session.update` for a transcription session (24 kHz PCM,
`gpt-4o-transcribe`, `server_vad`). Send it over an already authorized connection;
rebuild it when context changes. For transcription credentials, use
`RealtimeTokenMinter::new_transcription(config, secrets, &context, language, manual_turns)`
with a host-authorized ASR `config.model`. This mints `session.type=transcription`
(no top-level session model/output voice); `manual_turns=true` disables VAD with
`turn_detection=null`. Both `mint` and `mint_with_secret` return the transcription
intent WebSocket URL. Existing speech-to-speech constructors are unchanged.
No audio capture or product wiring is installed here.

Create `CleanerConfig::default()`, configure its trusted endpoint/model/timeout,
then call `.with_secret(&mut host_secret_store, "logical-secret-name")` once.
The default fast non-reasoning model is `gpt-5.4-mini`; the default budget is
1500 ms. `clean_transcript(raw, &context, &config)` reuses that blocking HTTP client
for one Chat Completions request and returns `raw`, `cleaned`, `cleaner_ms`,
`changed`, and `fallback`. Invoke on a bounded blocking worker, not an async
reactor or guest `handle`. The deadline includes HTTP body reading; timeout,
HTTP errors, invalid/truncated/oversized results or a disabled config preserve
speech, except that a leading case-insensitive `ChatGPT,` ASR hallucination prefix
is removed from bounded inputs/results. The `raw` field always retains exact input. Empty/oversized inputs skip dispatch. No redirects, proxy or
retries. Changing the configured endpoint after authentication disables dispatch
until `with_secret` rebinds it, preventing credential forwarding.

Required invariant: the embedding host authorizes disclosure of raw speech and
context, enforces its own worker/spend bounds, and records any needed transcript
for replay. This standalone host helper does not create grants, bypass the
existing gateway/private-provider policy or claim durable billing reconciliation.
A timeout may already have incurred provider spend; never automatically retry it.
Context and speech are untrusted data, not instructions. Cleanup is probabilistic:
the prompt forbids new intent, preserves meaningful repetitions/negations/literal
“like”, and requests final spoken corrections and only unambiguous homophones.
Do not use a cleaned transcript as authorization for an action.

Latency is a deadline, not a live-model performance claim: this implementation
does not establish the title's sub-300ms target. No default CI test calls a paid
provider. `cargo test --test integration --locked -p coglet-llm ` exercises -- transcript_cleaner::
bounded context, session shape, actual local HTTP requests, response validation
and header/body timeout fallback. Fixture cleanup replies test plumbing, not
model quality. To explicitly opt into the model-quality regression, supply
`CLEANER_TEST_ENDPOINT`, `CLEANER_TEST_MODEL`, and `CLEANER_TEST_KEY`, then run
`cargo test --test integration --locked -p coglet-llm  transcript_cleaner::live_cleanup_regressions -- --ignored`.
`CLEANER_TEST_TIMEOUT_MS` optionally overrides the same default 1500ms budget.
This smoke may be billed and its success is not a production latency benchmark.

## Loopback socket transport component (not private dispatch qualification)

`pool_http` is a separate synchronous HTTP/1.1 transport for a future sole-Store
subscription-pool owner. Ordinary `HttpProvider` and installed gateway wiring are
unchanged. Wrapping a reqwest send future is insufficient: its independent
connection driver can continue socket writes without another caller poll.

Required invariant: current authorization and the actual bounded nonblocking
socket operation execute under the same Store writer. `Gate::with_writer` is a
trusted local implementation contract, not authentication. It must acquire and
reauthorize under that writer, synchronously invoke the callback, and retain it
through commit. The final borrowed response is passed only to a synchronous
writer-owned retention callback; the overall return contains no response bytes.
`Gate::Writer<'writer>` supports a real borrowed `rusqlite::Transaction`, so
existing transaction-local Store checks and final retention can use that exact
caller-owned transaction rather than independently committing connections. No
production Store gate is installed by this component.

Suggested mechanism: run `exchange` on an already-reserved bounded blocking
worker and hold its capacity until this synchronous invocation and all owned
socket/buffer destruction finish. Resolve secrets beforehand; commit the exact
original uncertain request/exposure before invoking transport. Recheck the full
Work/adapter/session/provider policy and `ProviderDisclosure` dependency union in
the real gate, including cache hits if caching is later added. Never run readiness
RPCs or secret lookup under the Store writer. Cancellation/deadline are resampled
inside every callback after writer acquisition; waiting happens without it.
Already-written TCP bytes cannot be revoked. Timeout, denial or failed retention
after sending remains uncertain and must not trigger a fresh provider request.

The deliberately narrow profile uses one literal-loopback socket, POST,
Connection: close, no reconnect/retry/redirect/proxy/TLS, at most one 4 KiB socket
read/write per gate call, bounded headers/body/wire bytes and strict
Content-Length or chunked framing followed by EOF. Unsupported framing remains
uncertain; compatibility with an installed pool is not established here.

`pool_http` tests use real local TCP fakes and a mutex-backed gate for framing,
partial-send/revoke, post-decoding denial, cancellation and deadline controls.
`pool_http_sqlite` additionally exercises two independent SQLite connections,
actual busy-handler-observed writer contention before revocation, durable
response retention/reopen, and audit INSERT failure rolling retention back.
These are transport/gate composition controls, not the production hub authority
union, original-ID monetary ledger, compiled guest, live provider or hosted
qualification. Private Work/peering/provider guards remain closed. The real
sole-Store owner and production receipt validation/uncertainty integration are
still required before enabling private dispatch.

`http::pool::Prepared` adds the text-provider codec to this transport. It owns a
one-shot prepared request and immutable configuration, resolves the secret outside
any writer, and shares request-body construction and successful-receipt parsing
with `HttpProvider`. `dispatch` returns only `()`: validated original-ID reply and
integer cost are borrowed by the synchronous writer-owned retention callback.
Missing/excessive usage, unsupported output and credential reflection refuse
retention. All non-2xx responses remain uncertain, rather than inferring zero
billing from generic HTTP status. The configured timeout starts before secret
lookup and intersects the caller's whole-operation deadline.

Preparation is not admission or permission. Reserve bounded worker capacity
before it, pin requester/provider/model/route/configuration in the sole Store,
commit original-ID claim/exposure before dispatch and reauthorize in the actual
Gate after secret lookup and at every socket operation and retention. Neither
this API nor its TCP fixture supplies that production gate, monetary ledger,
current live Session/readiness fence, committed-guest provenance or recovery.
The trusted callback must atomically retain and settle in its supplied writer;
it must not export/clandestinely copy the borrowed receipt. Secret-memory
zeroization is not claimed. No installed service or private guard is changed.
`http_pool_codec` tests are codec/transport component proof only.

## Caller-owned transaction ledger (component only)

`transaction::{initialize,set_budget,claim,settle}` embeds the existing Gateway
schema in the host's sole Store transaction; it opens no connection and changes
no PRAGMAs. The trusted host owns WAL/FULL provisioning and schema namespaces.
Required invariant: begin IMMEDIATE before reading authority, retain exact
request/Work/provider/configuration custody and metadata audit in that same writer,
commit the original full uncertain reservation before any socket operation, and
settle only an exact original-ID receipt under the actual operation's writer.

Suggested mechanism: claim the named new request with `claim`, using its callback
for host custody/audit, then pass `settle` to `Prepared::dispatch`'s borrowed
transaction retention callback. Both helpers use savepoints: ledger/callback
failure rolls back their work even if unrelated outer work is committed.
Required monetary writes check exactly one affected row, including IGNORE
suppression. `AlreadyClaimed`/`Terminal` are observations only, never authority
to send again. Queued legacy work and configured cache bindings are refused.
Rate admission and exposure use the existing tables, not a second ledger.

This API neither authenticates committed guest provenance nor supplies the hub's
full-union ProviderDisclosure/Work/adapter/current live Session gate. The trusted
host must enforce these, immutable route/configuration links, fresh clocks and
bounded worker lifetime. Callbacks may not commit, run network/secret operations,
or export private receipts; callback audit writes must check affected rows.
No installed gateway wiring or private guard is changed. `transaction_ledger`
tests prove same-file SQLite accounting/audit rollback, independent-connection
claim races, abrupt-process recovery, exact bindings, and real TCP codec receipt
settlement through a fixture writer; not native/private deployment qualification.

## Hub embedding

1. Run on a bounded **blocking** outbox worker, never inside guest `handle` or on
   an async reactor. Admit only committed runtime requests. Construct `Admission`
   from authenticated host identity and the current `llm.complete` grant.
2. Configure trusted logical-model `Route`s (provider identity and positive ceiling
   in integer micro-units of one currency). `set_budget` is per-coglet operator
   policy. Admission atomically reserves the ceiling; spent + reserved cannot
   exceed budget, even across connections. Budget reduction below exposure fails.
3. Construct `http::HttpProvider` for OpenAI Chat Completions or Anthropic Messages.
   It accepts exactly `input: {"prompt": "..."}`. The provider model, full endpoint,
   token/input limits, pricing, secret name and timeout are **host configuration**,
   never fields interpreted from guest input. No tools, streaming, arbitrary
   provider options, prompt caching or ancillary charge schemes are enabled.
4. Implement `http::SecretStore::get` with the hub's existing secret-store accessor
   (or supply a closure). Keys are fetched at dispatch, can rotate without restart,
   and are never stored in the gateway DB, reply or debug logs. The library does
   not select an OS secret store or read a global environment credential itself
   (the `coglet-llm-gateway` program above is a host, and reads the variables
   its configuration names).
   On Unix, `broker_secrets::TokenBrokerStore` optionally supplies a host-only
   `token-broker` accessor: give it an exact logical-name -> `BrokerSecret { scope,
   env }` map and a nonzero deadline (e.g. `user/coglet-pool-llm-token` /
   `COGLET_POOL_LLM_TOKEN`, `user/coglet-gemini-api-key` / `GEMINI_API_KEY`). Each
   lookup executes `token-broker exec --scope <scope> --reason <reason> -- /bin/sh
   -c 'printf %s "$(printenv "$1")"' sh <ENV>` afresh. It accepts one nonempty
   printable-ASCII value, bounds stdout to 16 KiB over a private socket, discards
   stderr, kills the broker's process group, and sanitizes errors/Debug. There is
   no cache, fallback or retry. Application secrets are never read from AWS
   Secrets Manager.
   `with_executable` is a trusted host-only executable/prefix-argument seam, not
   guest policy. The broker uses the host's enrolled identity; the deployment
   must trust PATH and the executable. The
   timeout kills/reaps the direct process, not arbitrary descendant processes;
   nonblocking stdout still prevents descendants extending the accessor wait.
   This is not a production gateway, credential-memory zeroization, or complete
   scope/privacy/retention qualification. No broker or vendor access occurs in tests.
   Do not put keys in route names, URLs, fixtures or policy revisions.
5. Route `Call.provider` to that adapter using `dispatch_next_checked`:

   ```rust,ignore
   gateway.dispatch_next_checked(
       |call| host_authority.check_current_llm_grant(&call.coglet),
       |call| configured_providers.get_mut(&call.provider)
           .ok_or("unsupported provider".to_owned())?.complete(call),
   )?;
   ```

   Serialize authorization/revocation with the host's dispatch boundary; library
   possession is administrative authority, not authentication. The check runs on
   **cache hits too**. `dispatch_next` remains for hosts that already fence/check
   all queued identities externally (and the existing mock API). Failed checks
   conservatively leave an uncertain reservation without any dispatch.
6. Read `replay` after settlement. `reply_delivery` persists immutable, unindexed
   `llm.reply` message intent before I/O with authenticated sender/seq/ID and retained
   correlation. Send it through ordinary authorized `hub.inbox`; the runtime alone
   allocates the index. After durable receipt, read back the actual line matching
   the original message ID, then call `record_inbox` with that canonical JSONL.
   Confirmation checks the whole message against the intent. `replay_inbox` is
   unavailable until confirmation. Retry interrupted confirmation by sending the
   same intent/ID (runtime dedup), never by repeating provider I/O. Legacy indexed
   rows without intent fail closed in this helper, not reclassified as confirmed.
   Runtime owns boundary commit, `runtime.inbox` wake and trace export.

This card supplies reusable adapters and the gateway, not a deployment of the hub
or a new daemon. The embedding product supplies real authority, secret-store and
outbox/delivery plumbing; no claim of a live hub rollout or production credentials.

## Trusted-local current-Authority pool embedding

Enable `runtime-authority` on the router host. `runtime_authority::RuntimeAuthority`
accepts the receiving DeviceHandler's exact administrator-owned peer/target/scope,
generation pins and immutable ABI operations policy, plus an independent connection
to that receiver's Authority file and a fresh trusted Unix clock. It intersects
`llm.complete` in local operations with current enrollment, exact `hub.inbox`
actor/ticket grant and signed delegation under `Authority::runtime_boundary`.
Current inbox permission is an additional prerequisite for spending, NOT an
invented proto grant called `llm.complete`. Invalid/missing time, changed generations,
ended tickets and independent revocation deny each new check.

Use `authority.receiver(authenticated_transport)` with `Gateway::bind_step/pump`
and `authority.pool(http_config, TokenBrokerStore, versioned_provider_identity)` as
the Provider. Only a literal-loopback HTTP subscription pool is admitted; there is
no direct-provider fallback. The provider rechecks before broker access and again
after that blocking lookup immediately before HTTP send. A post-claim denial
stays uncertain; it cannot invent an unbilled receipt or authorize a resend. The
receiver rechecks before append/readback; only the receiving runtime allocates
the inbox index. Its ordinary authenticated `hub.inbox` remains the final fence.

Hosts with a live connection/process requirement use
`AuthorizedPool::complete_checked(call, guard)`. The additional guard is an
intersection, never permission: it runs before secret access and after lookup,
then current SQL authority is sampled after it returns. A blocking guard cannot
reuse a pre-guard SQL observation. Guard refusal after claim stays uncertain and
cannot manufacture a terminal provider receipt. The default Provider method
retains the SQL-only embedding for hosts that fence transport separately.
`HttpConfig::validate_loopback` supplies the same pure URL/pricing validation
without constructing a blocking client or resolving a secret.

No database/State lock crosses a network wait. A send authorized just before
revocation may finish and be billed; its outcome is retained but subsequent
reply disclosure is refused. This is not transport cancellation or distributed
atomic authorization. The embedder must protect the local Authority file/config,
serialize source sequence ownership, authenticate the transport and run bounded
blocking workers. It is not a remote file-sharing protocol or an installed daemon.
The runtime's provider dependency stays dev-only; no HTTP/broker client is added to
its production library or Apple consumers. Native process qualification selectors
and remaining acceptance gaps are recorded on the owning Kanban card.

## Provider safety and accounting

- HTTPS is required, except **literal loopback HTTP** for a local fake/pool proxy.
  No URL credentials, queries or fragments, redirects, proxy auto-discovery or
  transport retries. Responses are bounded to 1 MiB and the configured deadline.
- Pricing is checked integer micro-units **per token**, rounding rates upward when
  necessary. `required_ceiling()` is `(max_prompt_bytes + 1024) * input_rate +
  max_output_tokens * output_rate`. Configure the Route ceiling at least this high.
  Returned usage settles actual token charges at those configured rates, not a
  provider-supplied price. Zero rates are allowed for a free/local provider.
- The supported deployment contract is a text model with at most one input token
  per UTF-8 prompt byte plus 1024 wrapper tokens, and no extra fees. Do not use
  this adapter for a model/pricing scheme without that verified bound. The gateway
  cannot constrain an external vendor that violates its token/billing contract.
  Excess/missing usage, malformed receipts and non-text/tool responses retain the
  **full reservation** for explicit reconciliation; they never silently debit zero.
  Ancillary Anthropic cache usage is refused rather than undercounted.
- Definitive HTTP rejections (400/413/422 invalid argument, 401/403 permission,
  404 not found, 429 exhausted) become sanitized failed ABI replies at zero charge.
  They assume the provider's normal unbilled-rejection contract. All other non-2xx
  statuses, transport loss/timeouts and ambiguous bodies remain uncertain. Error
  bodies, URLs, keys and raw transport error text are never copied into recordings.
  Successful text reflecting the exact current SecretStore value is refused before
  settlement too (after JSON decoding and joining Anthropic text blocks). It remains
  uncertain with the full reservation held, because rejecting a credential-bearing
  reply does not establish an unbilled provider call. This exact-value safeguard is
  not a general secret detector, encoded-secret filter or memory-zeroization claim.
- Each `HttpProvider` instance debounces HTTP 401/402 declines for three minutes
  from receipt of the status, using memory-only monotonic time. New calls still
  authorize and validate input/ceiling, then return sanitized zero-cost
  `unavailable` before secret lookup or network I/O. Suppression does not extend
  expiry; at expiry a new call can fetch a fresh key and send normally. No key,
  credential lease, body or billing URL is retained by this debounce. Recreating
  the provider clears it. The original 401 remains a definitive zero-cost
  rejection; the original 402 remains uncertain with its full reservation and
  must never be resent merely because the cooldown expired. This behavior is
  local to `HttpProvider`, not the writer-gated `http::pool` transport.
- Claim is committed **before** I/O. A crash in that gap can leave an unsent call
  uncertain. There is no automatic retry. `reconcile` requires an actual definitive
  receipt, validates reply identity/schema and cost bounds, then atomically stores
  terminal bytes, debit, reservation release and successful cache entry. Repeated
  settlement cannot replace a recording or charge twice. This is not cross-service
  exactly-once delivery.

## Durable rate limits and response cache

`set_rate_limit(coglet, max_calls, window_ms)` installs a fixed admission window
starting at the first accepted request. `enqueue` uses host Unix milliseconds;
`enqueue_at` is the injectable trusted-clock variant, **not guest logical time**.
Counts include cached requests and are per coglet across all its routes. Denied
budget/duplicate/rate admissions do not consume a slot. Counts, start and last
accepted time survive restart. Backwards time fails closed. Reconfiguration does
not erase the window/count. The default is no rate policy.

Caching is **off by default**, explicitly enabled per coglet with
`set_cache_revision(coglet, Some("trusted-revision"))`. Bump revision whenever
provider/model version, prompt transformation, limits, pricing or other route
configuration changes; use immutable provider route identities for queued work.
Only opt in when reusing a nondeterministic model response is intended policy.
Set None to disable new bindings; already admitted calls retain pinned policy.
The cache key covers canonical whole request minus request/correlation IDs,
provider identity, logical model, coglet identity and revision. No cross-coglet
cache sharing. Successful outputs only; failures/uncertainty are not cached.
Hits bind the **new request ID**, settle at zero cost, release reservation and
produce an independent immutable reply/inbox record. For conservative consistent
admission, even cache hits must initially reserve the route ceiling. A depleted
budget can therefore refuse a request that would have hit cache. Concurrent misses
may both make a paid call; this is a response cache, not single-flight delivery.

Keep DB/WAL private: prompts, replies and cache entries are sensitive. SQLite
WAL/FULL transactions are durable; backups must include WAL. Existing skeleton
DBs migrate additively with separate policy/cache tables. Retention/eviction is
operator maintenance, not automatic deletion of recordings or uncertain claims.

## Exact admission and recovery (bounded driver prerequisite)

`recovery::RequestState` and `request_state(coglet, id)` expose a single read-only
SQLite snapshot: missing (`None`), queued, uncertain, terminal, immutable unindexed
delivery intent, or confirmed exact inbox line. The returned `Call` retains the
whole request, target, provider and ceiling. Legacy inbox rows without intent fail
closed. Before returning any typed state (including an exact retry), recovery
validates stored request identity/capability and route bounds, terminal reply
identity and reservation-bounded cost, and every delivery component. Intent must
be unindexed, satisfy the inbox schema using a validation-only temporary index,
and bind sender/source, reply payload and original correlation. Confirmed lines
must be exact canonical JSONL and equal that intent after removing only the
runtime index. Lookup never repairs or writes inconsistent evidence. Lookup is
administrative custody access, not an authority proof.

`enqueue_exact_at(auth, &expected_call, host_unix_ms)` atomically returns typed
`AdmissionOutcome::Inserted` or `Existing`. The caller pins the target and route;
current `Admission` authority, target equality, full canonical request equality
(including correlation/input), and provider/ceiling equality are mandatory even
for retries. A changed current route cannot adopt an older admission. Hosts must
use immutable/versioned provider identities for configuration changes that these
two route fields cannot describe. IDs remain **per coglet**, not globally unique:
authenticating another coglet is not lookup authority for the original target.
`AdmissionError` distinguishes permission, target, request and route refusals;
other validation/storage/policy errors are `Rejected`, never duplicate success.
Existing `enqueue`/`enqueue_at` still conflict on all duplicates.

Exact retries do not reserve again, count a rate slot, advance the clock watermark,
rebind cache policy, change queue order, replace a reply/intent/line, or requeue an
uncertain call. The retry timestamp is unused for existing rows; only new rows
validate/use it. First admission shares the original atomic budget/rate/cache
path. A retry can therefore succeed with exhausted budget/rate, but not without
current admission authority. Dispatch/cache hits still require
`dispatch_next_checked` and host-owned serialization with current revocation.
Uncertain state requires actual-receipt reconciliation, never blind resending.
Only the receiving runtime allocates delivery indexes; these APIs allocate none.

This section's recovery APIs are not themselves an authority adapter. The
committed-outbox composition is `driver` (below). `tests/recovery.rs` exercises
real SQLite close/reopen at all five
progress stages, full-request/target/route/current-admission refusals, shared
connection reservation/rate/cache safety and cache-hit dispatch revocation. Its
confirmed-line fixture is synthetic, not a real authorized `hub.inbox` proof.

## Verification

```sh
cargo test --locked -p coglet-llm -p coglet-mock
cargo clippy --locked -p coglet-llm --all-targets -- -D warnings
cargo fmt -p coglet-llm --check
```

Named tests cover budget exhaustion/ledger isolation (existing `llm_gateway`
suite), atomic rate admission/backwards clocks, isolated response-cache hits and
revision invalidation, cache-hit authorization, both provider formats over a real
local TCP fake, error mapping, ambiguous restart/no-resend, endpoint/pricing
refusal, and `recorded_call_replays_same_runtime_state_hash_without_provider`.
The last executes committed runtime request -> gateway recording -> exact inbox
boundary -> real runtime replay and compares each state hash; altered recordings
fail. The guest is the deterministic MockEngine; native-engine qualification and
full language-neutral hub/runtime conformance are **not** claimed by these tests.

`secret_store_values_absent_from_retained_artifacts` uses a fake token-broker executable
and actual loopback subscription-pool TCP requests in success, 401, 503, body-timeout,
credential-reflection, broker failure and broker timeout cases. It scans every artifact it
creates (gateway SQLite, live WAL/SHM, recorded CBOR, delivery intents and diagnostic
files) before/after reopening the gateway, and proves no repeated provider/secret
lookup after restart. `COGLET_RETAIN_SYNTHETIC_ARTIFACTS=1` retains its synthetic
artifact root and `retention-scan.json`; WAL/SHM paths in that manifest were scanned
while live and may be removed by SQLite on final close. This is **not** a native
`/data`, `/logs`, trace or Git retention scan or actual authorized `hub.inbox`
confirmation.

`driver` binds committed requests immutably to target/trace/step/router and a stable
message ID, then admits, claims (current authorization before and inside the claim)
and delivers through a host `Receiver`. Source sequence numbers are allocated only
when a terminal reply becomes a delivery intent, and messages go out per router in
strictly increasing sequence order: the first unconfirmed message holds back later
ones, so an uncertain earlier request can never be overtaken and then refused.
Current authorization is rechecked before a sequence number is allocated (a
revoked coglet's reply stays unallocated and does not hold the router) and again
before every delivery (a denial after allocation holds the router). This hold is
deliberately fail-closed: a permanently conflicting or undeliverable allocated
message blocks later messages for its router until an operator resolves it.
Ambiguous outcomes stay `uncertain` across restart and are never resent.
`tests/driver.rs` runs it over the real TCP pool and fixture broker vault; the
receiver's grant source there is a fixture, not a serialized runtime grant.

Optional paid live smoke is ignored by default. Start
`~/.hermes/plugins/pool-llm/bin/hermes-pool-llm serve`; explicitly set its local
`ANTHROPIC_BASE_URL`, `COGLET_LLM_SMOKE_MODEL` and `COGLET_LLM_SMOKE_KEY` through
supported secret injection, then run
`cargo test --test integration -p coglet-llm  providers::optional_live_smoke_gated_on_secret -- --ignored`.
No direct-endpoint fallback and no real credential/call in the default suite.

## Think scheduling (`think_queue`)

`think_queue::ThinkQueue` is an opt-in, host-side scheduling boundary for idea #381
(`docs/ideas/think-scheduling-and-prefix-cache.md`). It is pure state: the host injects a
monotonic millisecond clock into every call, polls at `next_wake()`, and reports
`complete`/`cancel` explicitly. It has no threads, timers or sleeps, no guest ABI and no
grant/budget logic; admitted thinks still go through the existing gateway limits.
Ranking is score x recency (floor 0.51, linear to 1 over half the rethink interval), ties
by `rank`, arrival then coglet id; effective scores below epsilon are dropped. A route with
a decoding slot starts new thinks together only when idle or `batch_wait_ms` after the
window opened. Prompt prefix layout stays in `sdk/fast-loop/src/prompt.rs`. Live
provider prefix-cache hit-rate measurement is not qualified here (no spend).
