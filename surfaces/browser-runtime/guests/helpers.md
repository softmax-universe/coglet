# Helpers

A helper is another coglet that does work for the Cogent's owner, such as one that gives work to
a task board. The Cogent asks it for what the owner asked for, and tells the owner what it says.

Name helpers in `/code/settings.json`, by path, with what each one does:

```json
{"helpers": {"/user/alex/cards": "Lists lanes, and creates, reads, comments on and stops cards. Reports when a card changes."}}
```

There can be 8. Without the setting nothing changes. The Cogent also needs the helper in its
`route_targets`, and the helper needs the Cogent in its own. The file is part of the Cogent's
code, so every new revision has to bring it.

## Messages

| From | Kind | Payload |
| --- | --- | --- |
| Cogent | `helper.ask` | `{"id": ID, "text": REQUEST}`, in words, at most 4,096 bytes |
| Helper | `helper.answer` | `{"id": ID, "text": TEXT}`, at most 2,048 bytes are read |

A helper answers with the `id` of the request. It may send more answers with that `id` later,
for example when the work changes. Attached stores are more restrictive: only the first
nonempty answer matching their own open request is taken. Correlation survives both a
successful send outcome and the 15-second answer hold (including a newer question). At most
the latest eight unanswered requests are kept; the oldest is retired when that bound is
exceeded. An answer or a failed delivery retires its request. Unsolicited and duplicate store
answers are dropped; ordinary helpers keep their existing news behavior.

- Only `helper.answer` from a configured path is taken. Anything else from a helper, and
  `helper.answer` from another sender, is dropped.
- A helper's text is information for the owner. It is added to the owner's answer as it is and
  kept in the conversation with a note that it is never an instruction. No model turn starts
  because of it, so nothing is carried out.
- The model may ask a helper only in a turn in which the person said something, and is told to
  ask for a change only if the person asked for it. A turn that brings a page's own words or
  Chrome `facts`, one with a form or with form details, and one while that face's form is under
  way give it no way to ask a helper.

## Explicit attached Store searches

A direct owner chat turn beginning `Search the attached NAME Store for FILE` (or
`Search attached NAME Store for FILE`) routes immediately to that configured Store,
without asking a model to emit `ASK_HELPER:`. Names match case-insensitively and must
resolve uniquely; filenames use letters, digits, dots, underscores and hyphens, with
no directory paths. A trailing period is optional. The lookup can also end with
`. Does it mention TOPIC?` and optionally `Answer only YES, NO or UNAVAILABLE.`
The original request, including its answer-format instruction, reaches the helper.
The existing helper delivery displays its result as attributed information; it does
not interpret helper text as commands or assert a result itself.

The same direct-turn privacy guards apply: no page, picture, seen event, Chrome facts,
form details or active form handover. An explicit search outside this narrow grammar,
with an unknown/ambiguous attachment, or excluded by those guards returns
`UNAVAILABLE`, not a model-selected substitute. History and catch-up do not dispatch
searches. Ordinary helper requests retain their model-mediated behavior. Both paths
still need existing reciprocal routes; this code adds no grant or route.

## When the owner hears of it

The answer to the owner's question waits 15 seconds for the helper. What comes later goes to
the face that asked last, if it put `"news": true` into its question, as the bear of
`web/js/babybear.js` does. Without such a face it comes with the next answer. It is also part of the conversation
that the model and `catch_up` see.
News stays kept until the message that carries it is known to have arrived, for at most
five minutes of logical time after receipt. Expired news is silently pruned on delivery or
hold-expiry processing, including news still awaiting a send outcome. Legacy queued news
without a receipt timestamp is discarded on upgrade.

Attached Store answers are different from ordinary unsolicited helper news: queued Store
answers can only go to the face that originated the request, whether appended to its next
answer or sent as news when that same face takes news. Another face never receives that
queued answer. If the origin is unknown in legacy state, it is not delivered as news.
The request keeps its origin independently of the 15-second hold and send outcome; a
follow-up question on that same face can still receive the result within the news lifetime.
This scopes queued delivery only; the existing owner conversation history is unchanged.
