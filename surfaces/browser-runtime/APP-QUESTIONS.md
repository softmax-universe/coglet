# First-party app questions v1

Behavior change, using existing `router.send` and reply-to faces; no new grants.
Presence is a client claim, not permission. Never infer a destination from IP.

## Computer identity and registration

Cooperating first-party clients use `$HOME/.config/softmax/computer-id`: one
random UUID written once by a participating app, UTF-8 plus newline. It is
nonsecret, not a hardware identifier. A missing/invalid file means unknown
computer. Athena creates it; the Softmax listener reads it. No domain socket or
direct Athena-to-Softmax registration is involved.

A packaged page may supply `meta[name=coglet-app]` containing a bounded JSON
claim. The browser runtime forwards it as `register.app_claim`; invalid claims
fail locally. No page reporting is enabled. Names are generic application/device
labels, never titles or session contents.

## Routed request and answer

The owner client reads a fresh `GET /v1/runtimes/apps` SSE snapshot and selects
exactly one runtime matching app ID and local device ID. Zero means unavailable;
multiple means ambiguous, never choose the first. The request goes to the owner's
selected Cogent using the existing `:ask` endpoint:

```json
{"kind":"cogent.ask","body":{"number":7,"app_question":{"id":"unique-request-id","runtime_id":"live-connection-id","target_path":"/user/person/runtimes/window/babybear","text":"What is on screen?"}}}
```

The Cogent relays `athena.question` with the `app_question` object using its
existing route targets and the owner's send ACL. Neither client installs grants.
The receiver is the ordinary packaged Babybear session guest. Its local page binds
the selected owner Cogent and live runtime ID after face attachment. Only that
sender and runtime may submit a question. Duplicate IDs and concurrent requests
are refused. The page hands the request to Athena's existing observe/act handoff;
every action still passes delegation. No model action line from another face is
executed directly.

The page submits `app-question` with `{id,say}`; the guest sends
`athena.answer` with `{id,runtime_id,say}` back to its bound Cogent. The Cogent
accepts only the outstanding ID, runtime and target sender, then answers the
original reply-to face with its original `number`. Requests expire after two
minutes. Disconnect, stale destinations, denied routing and no answer are not
success and must not trigger an automatic second send. Unknown outcomes require
checking before retrying. Presence is never copied into conversation history.

## Witnesses

| Behavior | Test |
| --- | --- |
| Bounded registration claims | `dev/app-claim.test.mjs` |
| Unique local destination; absent/ambiguous/invalid refused | `app_presence::apps::tests::destinations_are_live_unique_and_computer_local` |
| Receiver owner/runtime/duplicate fences and correlated reply | `picture_tests::app_question_owner_runtime_correlation_and_reply` |
| Cogent relays to original face, rejects wrong sender/runtime | `picture_tests::app_relay_keeps_reply_face_and_rejects_wrong_owner_or_runtime` |

Stored Cogora face/Cogent templates must contain the same reviewed guest build as
the packaged runtime before installation can accept it. These source changes do
not publish templates, release artifacts or install anything. Qualification of
installed templates and live routing belongs to the separately authorized install
card, not these disposable tests.
