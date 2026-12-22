# ADR-0055: Built-in `llm.chat` gateway capability

Status: Proposed

## Context

`spec/abi.md` and `spec/capabilities/bindings.md` define `llm.complete` as the
sole built-in ABI `llm` capability in v0. Today `crates/coglet-llm`'s HTTP
codecs accept only single-prompt (`{"prompt"}`) or single-turn
(`{"system", "user"}`) inputs, reject provider tool calls and non-text content
blocks, refuse Anthropic prompt-cache token usage, and support only OpenAI and
Anthropic endpoints.

Agentic coglets that need multi-turn message history, provider-native tool
declarations and tool calls, structured JSON outputs, extended thinking
passthrough, prompt-cache accounting, or multimodal `/data/` attachments should
not have to step outside the deterministic Wasm coglet runtime into ad-hoc host
planners, nor should existing `llm.complete` grants automatically expand to
multi-turn tool-calling traffic.

## Decision

1. **Distinct built-in capability (`llm.chat`).**
   Add `llm.chat` alongside `llm.complete` in `spec/abi.md` and
   `spec/capabilities/bindings.json`. Both use the frozen `abi:llm-request` and
   `abi:llm-reply` wire envelopes (`profile-map` `input` and `output`), requiring
   zero changes to the Wasm ABI framing, WAL schema, or `llm.reply` inbox
   delivery. Hub/runtime grants authorize `llm.complete` and `llm.chat`
   independently: granting `llm.complete` never authorizes `llm.chat`, and vice
   versa.

2. **Canonical provider-neutral `profile-map` contract.**
   `llm.chat` requests carry `messages` (`user`, `assistant`, `tool` roles with
   typed content blocks `text`, `tool_use`, `thinking`, `redacted_thinking`, and
   `file_ref`), optional `system` (string or block array with optional
   `cache_control: "ephemeral"`), optional `tools` (JSON Schema parameters using
   the deterministic integer-only `profile-map` subset), `tool_choice`,
   `response_format` (`json_object` or `json_schema`), `thinking` (`enabled` +
   `budget_tokens` or `disabled`), `temperature_millis` (`0..=2000`, integer
   fixed-point to preserve the no-float CBOR profile), `max_output_tokens`, and
   `stop_sequences`.

   Replies normalize to `text`, `content` (preserving `text`, `tool_use`,
   `thinking` with opaque `signature`, and `redacted_thinking` blocks verbatim
   for multi-turn replay), `tool_calls` (convenience projection of `tool_use`
   blocks), `stop_reason` (`end_turn`, `tool_use`, `max_tokens`,
   `stop_sequence`, `content_filter`), and integer token telemetry
   (`input_tokens`, `output_tokens`, and optional `cached_tokens`,
   `cache_write_tokens`, `reasoning_tokens`).

3. **Four HTTP provider adapters.**
   `coglet-llm` supports `Api::OpenAi` (Chat Completions), `Api::OpenRouter`
   (OpenAI-compatible + Anthropic/Gemini `cache_control` and `reasoning` /
   `reasoning_details`), `Api::Anthropic` (Messages API with strict tool-result
   coalescing, `thinking`/`redacted_thinking`, `cache_control`, and
   `output_config.format`), and `Api::Gemini` (`generateContent` with
   `x-goog-api-key` header auth—never URL query keys—`functionDeclarations`,
   `functionCall`/`functionResponse`, `thought`/`thoughtSignature`,
   `responseJsonSchema`, and `inlineData`).

4. **Worst-case reservation ceiling, prompt caching, and security boundaries.**
   - **Tools are advisory, never grants.** A model emitting `tool_calls` never
     executes tools in the gateway and grants no capability. The coglet
     validates tool calls and emits ordinary host-gated `Action`s or local
     `/data/` operations.
   - **Full-payload credential scrub.** Before any `llm.chat` receipt becomes a
     durable `llm.reply`, the gateway recursively scans every string field
     (text, tool call names/IDs/arguments, thinking/signature/redacted blocks)
     and refuses any reply containing the provider credential.
   - **Conservative billing ceiling.** `HttpConfig` reserves:
     `(max_prompt_bytes + 1024 + max_tool_overhead_tokens + max_media_tokens) * max(input_rate, cache_write_rate, cache_read_rate) + max_output_tokens * output_rate`.
     Non-zero cache creation/read tokens are billed at configured cache rates
     and remain refused fail-closed when cache pricing is not configured.
   - **Host-resolved multimodal `file_ref`.** Media bytes stay outside the WAL.
     Guests reference canonical `/data/...` paths with an allowlisted MIME type
     (`image/png`, `image/jpeg`, `image/webp`, `image/gif`, `application/pdf`).
     The gateway resolves bytes only through an explicit host-supplied
     `MediaResolver` pinned to the coglet's committed `/data/` snapshot, capped
     by `max_media_bytes` and failing closed when no resolver is configured.

## Consequences

- Existing `llm.complete` callers, grants, fixtures, and Work admission paths
  remain completely unchanged.
- `llm.chat` requests and replies are replayable, deterministically encoded in
  canonical integer-only CBOR, and accounted in the same durable two-phase
  SQLite spend ledger.
- Guest SDKs (`sdk/guest-rust`) can provide a reusable persisted multi-wake
  tool-calling loop over `llm.chat`, `Action` emission, `action.outcome`, and
  `runtime.timer`.
