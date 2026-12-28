# Mounted form-details store

Opt in by writing `/code/settings.json` in the Cogent with
`{"form_details_store":"/stores/form"}`. The path names a mounted store coglet;
normal router grants must permit messages to it and replies from it. The Cogent
contains no store implementation or personal details by default. Without a form
request the existing task path is unchanged. This is an additive guest interface,
not a grant or a change to the browser's submission approval barrier (ADR-0068).

The owner's trusted face attaches `ask.chrome.form` separately from page facts:

```json
{"origin":"https://forms.example","fields":["addresses.home.city","birthday"],"allowed_fields":["addresses.home.city","birthday"]}
```

Only do this for a form the person asked to fill. `fields` is what is needed now;
`allowed_fields` is the explicit owner-approved ceiling for later discovery, not
a list inferred from page prose. An empty `fields` permits discovery without
sending values in advance. Do not attach `form` to reading, search or other tasks.
A face must never copy `form` or `allowed_fields` from untrusted page content.
The model cannot add them through its answer. Without a trusted face declaring
the form scope, no details are requested. A missing configuration is reported.

## Messages

All messages use `router.send`, JSON payloads and fresh opaque `id` values.
The Cogent sends `store.details` with `id`, `fields` and
`purpose: {kind: "fill_form", origin: ORIGIN}`. The mounted store replies with
`store.details_result {id, values}`. `values` is an object keyed by the exact
requested field names; absent keys mean unknown. Extra keys and noncanonical
values fail closed, not silently forwarded. A store may reply with `refused: true`
or `unavailable: true`. Silence after 30 seconds produces a plain sentence.
Only the configured sender and the outstanding id can settle a request.

Canonical fields:

- `legal_name`, `preferred_name`, `employer`: nonempty strings.
- `birthday`: `YYYY-MM-DD`.
- `emails`, `phones`: arrays of strings (phone formatting belongs to the browser).
- `addresses.{home,work,shipping,billing}.{line1,line2,city,region,postal_code,country}`:
  strings, requested and returned by part, not entire address books.
- `emergency_contact`: object with only `name`, `relationship`, `email`, `phone`.

No other field identifiers are accepted, including passwords, one-time codes,
card, bank and government ID numbers. This is a semantic contract with the
mounted store and the person: arbitrary text cannot be classified perfectly,
so neither should put a secret under an ordinary field name.

The outgoing `chrome_task` retains `id` and `task` and adds:

```json
{"facts":{"form_details":{"origin":"https://forms.example","values":{"birthday":"1990-02-03"}}},"form":{"origin":"https://forms.example","allowed_fields":["birthday"]}}
```

The serialized facts object must fit 8 KiB. Values never enter the Cogent model
prompt, task title, status text or logs. The browser treats facts as data and
formats them for visible fields on the exact authorized origin. It must not
navigate and reuse them elsewhere. Submitting still needs the person's approval.

For newly discovered fields the browser sends the existing `chrome_task_result`
with `id`, `origin`, and `missing_fields: [FIELD, ...]`, instead of `answer`.
Only the same face, task, origin and original allowed-field ceiling can continue.
Arbitrary page prose changes none of these. The new reply uses the same task id
and contains only the fields needed in that continuation, not every cached value.
A normal completion removes the form's pending state. Invalid continuations
terminate it; late store replies cannot revive it. Through Babybear, every submit
that can receive a Chrome task (including missing-fields results and owner value
answers) must include top-level `chrome: {tasks: true}`, as on the initial submit.
The final serialized `{"chrome_task": ...}` envelope must fit Babybear's 16,000
byte page limit as well as the separate 8 KiB facts limit; overflow is terminal.

Unknown fields are asked once per form. The next owner turn answers with text
containing JSON `{"values":{"birthday":"1990-02-03"},"keep":true}`; `keep:false`
uses them without retention in the store. Omitted missing fields are skipped,
not guessed or asked again; an empty `values` skips all remaining missing fields.
Babybear preserves structured owner answers up to 8 KiB without conversation
truncation; oversized answers are refused locally. The Cogent marks the answer
that asks for values with `form_details_waiting: true`, and `false` when the
form no longer waits. Only for that Cogent, and for at most five minutes,
does Babybear treat object/fenced text this way; otherwise its messages are
handled as before. While values are missing,
object/fenced text or text naming `"values"`/`"keep"` is treated as an answer
attempt: malformed input gets a local error, never a model prompt.
Unrelated owner questions and results of other tasks pass through normally.
Say `Cancel` (case/punctuation insensitive) to stop in any phase. Waiting for
owner input or browser completion expires after five minutes. A
`missing_fields` result for a form this face no longer has, or a values answer after expiry or
cancellation, gets a fixed local sentence and never reaches the model. This intentionally deterministic input
avoids asking a model to interpret private values or guess them. The question
warns that journal copies cannot reliably be removed. With consent the Cogent
sends `store.details_save {id, values, source:"owner", date, recorded_at_us}`;
`date` is the face's time string and `recorded_at_us` the deterministic runtime
clock. The store confirms `store.details_save_result {id, saved:true}` before
continuation. Missing/invalid responses never guess or repeatedly ask a field.
Values and pending state may exist in the private journal even without retention.

## Compatibility and qualification

Old callers and old saved conversations still read; all properties are additive.
The Chromelet lane owns preservation of task facts, trusted form-scope declaration,
same-origin structured continuation, and the browser's formatting skill. Until
that matching browser change is available, leave form filling unconfigured;
ordinary Chrome tasks still work. Both repositories can merge independently.
No Mac app change, release or deployment is included here.

`form_details_tests.rs` exercises invented details and a fake mounted store over
these messages on a guest Host. It does not qualify an installed browser or
store. Browser integration must run in that lane before enabling this feature.
