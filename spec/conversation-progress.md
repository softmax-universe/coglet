# Conversation v10: steps and moods

This extends the app-private `softmax/conversation/1` transport, not the frozen
Router or adapter protocols. It grants no tool, action or provider authority.
The existing length-prefixed JSON framing and limits are unchanged.

## Negotiation

A router supports versions 1–10. A runtime that can show these messages includes
10 in `hello.versions`. The router chooses the highest shared version. The
8-entry Hello bound is unchanged; `OFFER_V10` is `[1,4,5,6,7,8,9,10]`. A runtime
may offer another subset within that bound. Versions below 10 MUST NOT receive
`turn_progress` or a newly introduced mood name. Existing offers and the older
message shapes remain unchanged.

## Steps of a turn without words

Router to runtime:

```json
{"type":"turn_progress","turn_id":"t","step":"searching"}
```

- `turn_id`: the existing turn id, 1–128 ASCII letters, digits, hyphens or underscores.
- `step`: exactly `thinking`, `searching`, `reading` or `working`.
- No other field is allowed. No text, query, address, path or tool arguments.

`thinking` means a model request is starting. `searching` means an actual lookup
is starting; `reading` means an actual read; any other tool is `working`. A
router forwarding a conversation to another coglet knows only that it is
`working`, not what the coglet is doing. A lookup classification MUST be based
on the operation, never on the person's words or model prose. A newly added
operation defaults to `working` until its more precise kind is known.

A step holds until the next one, words/audio, completion or error. Steps are
turn-scoped decoration: they MUST NOT open proactive turns, extend a deadline,
enter conversation history or persist. The runtime drops them for retired ids.
Only an open turn may send them. A cancelled or failed turn sends no later steps;
`turn_done`, `conversation_error`, local cancellation and disconnect clear the
presentation. A progress-only turn still needs a terminator.

The router sends at most one step per 250 ms per turn. A burst replaces the
pending step with the latest *actual* one; a delay may deliver that step but MUST
NOT invent one or keep repeating it. Pending steps are dropped when words begin
or a turn ends. Steps MUST NOT block words/audio. When the bounded writer is
full they may be dropped. No extra model request is made to select a step.

## Moods and gestures within one reply

`face_mood` is unchanged: `turn_id`, `name`, `intensity` (0–1000) and `duration_ms`
(0–60000). A turn may contain several, including between chunks. Mood frames
are decoration, never terminators. The shared named list and older-expression
fallbacks are `coglet_proto::conversation::MOODS`. It includes the six original
expressions and the bundled bear library's emotions and gestures. Gestures play
once; moods hold for their duration. Renderers show a nearby expression when
they cannot play a named behaviour; unknown names never fail a conversation.
A sender to a runtime below v10 maps a listed new name to its original-expression
fallback. Names not in the list retain their earlier handling.

## Coverage

`coglet-proto` checks the closed JSON shape and shared mood list against the
bundled behaviours. The host's `app_presence::progress` integration test drives
real loopback model requests, a held tool, cancellation with a late result, two
moods in one reply and a v9 runtime. `face_presence` tests the burst limit and
retirement of pending steps when words start or a turn fails. These do not
qualify native rendering, animation or audio output.
