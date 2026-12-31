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
the latest eight request bindings are kept; the oldest is retired when that bound is
exceeded, including any held answer and outstanding send tracking. Retirement never leaves
a held delivery authorized without its request's privacy binding. An attached Store answer or a failed request send
retires its request. Ordinary answer delivery retains its binding for follow-ups
with the same ID, origin, consent, privacy scope and original expiry. Unsolicited and duplicate store answers are dropped; ordinary helpers keep
their existing news behavior.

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

Model-initiated requests hold the numbered answer for 15 seconds; direct Store searches
hold it for 30 seconds because they skip the model. A held result answers that question
directly, with its introductory words. Later results and send-failure notices are standalone
`{"news": TEXT}` only to the request's originating face, only if that request opted into
`"news": true`, and only within five minutes of request creation. A newer question does not
suppress that standalone notice. No result is queued, retried, or appended to another reply.
Ordinary unsolicited helpers may send standalone news to the last news-taking face;
non-news probes never replace that face. Attached Stores cannot send unsolicited news.

Request bindings expire lazily on processing and saving, without additional host timers.
Legacy queued news is discarded on first wake. Legacy errands are accepted only while
holding an answer; missing origin or news consent never authorizes late delivery.

Only delivered answers enter history. Ordinary helper answers retain their untrusted
framing in shared conversation history. Attached Store answers instead enter `store_past`,
a separate face-bound reference list (at most four entries, 8 KiB serialized and five minutes).
Only an unscoped model turn from that same face sees these references in its rules, marked
as information and never instructions. Shared `past` and `catch_up` never contain these raw
Store answers. Pausing memory preserves both existing histories without adding entries.
Older Babybear guests remain tolerant of `helper_news` from older Cogents during rollout;
new Cogents never send it and the web client never splices standalone news into speech.

Request IDs generated by the guest use the existing 32-character lowercase hex
namespace. An answer in that namespace without a live binding is dropped even
after lazy pruning or bounded eviction; it never becomes unsolicited news.
Ordinary follow-ups use their original live request ID; independent unsolicited
updates use a separate ID (or no ID).
Model answers that saw face-private Store references are delivered normally but
not retained in shared conversation history, including helper-request summaries
and subsequent Chrome task outcomes. This scope travels with the waiting turn and
helper request binding, including ordinary helpers. Delivered derived helper results
enter the same bounded face-private reference list, never shared history.
Completed model exchanges using private references are also retained there, so
matching-face follow-ups work without exporting them to other faces or catch_up.
