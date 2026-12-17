# AIDE 2 adapter

Connects one coglet to the apps of one Softmax workspace. It dials Softmax's relay as the
workspace's cogent and speaks [AIDE 2](https://github.com/softmax-universe/aide-sdk/blob/main/PROTOCOL.md)
there, and the [adapter protocol](../../spec/surface-protocol.md) to `cogletd`.

```
app ── AIDE SDK ── Softmax relay ── coglet-aide ── private socket ── cogletd ── coglet (Wasm)
```

It translates and decides nothing. What an app registered, which thread it is in, which sensors to
subscribe to and whether a request is a repeat are the coglet's to remember, so they are journaled
and replayed with the rest of its state.

## Operations

The operations are fixed and pinned in
[aide.catalog.v1.json](../../spec/products/aide/aide.catalog.v1.json), generated from
[aide.cddl](../../spec/products/aide/aide.cddl) by `spec/tests/build_aide.py`. An app's own sensors and
actuators are data inside them, so a new app or a changed registration needs no new catalog. JSON
travels as text, because the coglet wire profile has no floats: at most 261,000 bytes to the coglet in an event,
and 1,000,000 otherwise. A larger request is answered `too_large` for the coglet.

| Operation | Kind | Carries |
| --- | --- | --- |
| `aide.request` | event | Any request from an app: `hello`, `chat.send`, `chat.history`, `chat.cancel`, or one added later. Answer it with `aide.reply`. |
| `aide.sense` | event | A sensor reading |
| `aide.closed` | event | The app left, or the relay connection was lost |
| `aide.reply` | action | The answer to an `aide.request`, by its `app` and `id` |
| `aide.chat_message`, `aide.chat_state` | action | `{app, params_json}`, sent as that AIDE message |
| `aide.act`, `aide.pull`, `aide.subscribe`, `aide.unsubscribe` | action | The same, as a call. The outcome is `{ok, body_json}`: the app's result, or its JSON-RPC error. |

`app` is the relay's id for one connection. An app that reconnects gets a new one.

A call *succeeds* when the app answered, even with a refusal (`ok: false`). It fails as `unavailable`
when it could not be sent or the app left first. In the second case the app may have acted.

While the coglet is busy its events wait in the adapter. Apps take turns, and each app's events stay in order. Of a
sensor's `value` readings only the newest waits; its `events` readings all do. At 64 waiting events for one app,
further readings are missed (the sensor's `seq` shows it) and further requests are answered `busy`.

## What the coglet must do

- Answer an unknown `aide.request` method with the `unsupported` error.
- Treat a repeated request `id` as the same request, on any connection.
- Take each `hello` as replacing that app's last one, and subscribe again after it.
- Give up on its own calls after a while. If the adapter or the runtime restarts first, no outcome comes.
- Make at most 64 calls at a time. The rest are rejected as `resource_exhausted`.
- Not rely on `aide.closed` after its own runtime was down. An action for an app that has gone, or has not
  been heard from on this relay connection, is rejected as `not_found`.

[`coglets/aide-echo`](../../coglets/aide-echo/src/lib.rs) does all of this in one file, without a model.

## Running it

`cogletd` listens and the adapter connects. Both get the same binding file, with exactly one coglet:

```sh
cogletd --surface-service-socket RUN/link/control BINDING.json "$(id -u)" STATE.wal SETUP.json \
  --trusted-extension-catalog spec/products/aide/aide.catalog.v1.json "$(cat spec/products/aide/aide.catalog.v1.sha256)"

uv run --project surfaces/aide coglet-aide --socket RUN/link/control --binding BINDING.json \
  --ledger RUN/aide.ledger --bootstrap WORKSPACE.json
```

`WORKSPACE.json` is the file Softmax writes into a workspace: `{workspace_id, credential, platform_url}`. The
file is read again for each connection, so the credential can be rotated. Both processes run as one user.

The coglet may use every operation unless `--allow` names the only ones it may, as in
`--allow aide.request --allow aide.reply`. Its manifest's `required_capabilities` is what it needs, not a limit.

The adapter is in the workspace only while the runtime is connected, so apps see the cogent as absent
during a restart and say `hello` again afterwards. Remove a stale control socket before restarting `cogletd`.

## Limits

- **One permission for all of an app's actuators.** `--allow` says whether the coglet may use `aide.act`, not
  which actuators.
- **The workspace's owner only.** A bootstrap with `frontend_bindings`, which tell several people's connections
  apart, is refused.
- **100,000 actions per ledger.** The SDK never discards a receipt. At the limit the link closes, and the adapter
  needs a new ledger and identity.
- **No lifecycle socket.** Sleep, wake and the inference lease are still the workspace harness's.

## Checks

```sh
cd surfaces/aide && uv run --locked pytest   # the adapter against a stand-in relay
bash surfaces/aide/check-native.sh           # an app, the adapter, cogletd and a compiled coglet
```

Neither reaches Softmax. The stand-in relay is written from the protocol document.
