# Mounted form-details store
Opt in with `/code/settings.json`: `{"form_details_store":"/stores/form"}`. Mount a store coglet at that path with ordinary router grants permitting requests and replies. Without configuration ordinary tasks are unchanged. This additive interface changes no grants or submission approval requirement (ADR-0068).
## Trusted scope and browser handoff
Only for an owner-requested form, the trusted face attaches `ask.chrome.form {origin, fields, allowed_fields}`. Example: `{"origin":"https://forms.example","fields":["birthday"],"allowed_fields":["birthday"]}`. `fields` lists current needs (possibly empty); `allowed_fields` is the explicit owner-approved ceiling. Never derive either scope or origin from page prose. The model cannot add scope through its answer. Other tasks receive no details.
Outgoing `chrome_task` retains `id` and actionable `task`, adding `facts.form_details {origin, values}` and `form {origin, allowed_fields}`. Serialized facts must fit 8 KiB; the whole `{"chrome_task":...}` must fit 16,000 bytes. Overflow terminates the form. Values are data, never model instructions, prompts, task titles, status text or logs. The browser formats canonical values for visible fields on the exact origin; never reuse them on another site. Submitting still needs the person's approval.
Discovery returns `chrome_task_result {id, origin, missing_fields:[FIELD,...]}` instead of `answer`. Same face/task/origin and original field ceiling are checked. Continuation discloses only currently requested fields. Invalid continuations terminate; late store replies cannot revive them. Every Babybear submit that can receive a task, including continuations and owner answers, needs top-level `chrome:{tasks:true}`. Normal browser completion closes pending state.
## Store messages and canonical values
All messages use `router.send` with JSON and fresh opaque `id` values.
`store.details {id,fields,purpose:{kind:"fill_form",origin}}` expects
`store.details_result {id,values}` from the configured store and matching id.
Absent keys mean unknown; extra keys/noncanonical values fail closed.
`refused:true`, `unavailable:true` or 30 seconds of silence gets a plain sentence.
Canonical fields (strings are nonempty, control-free, at most 512 bytes):
- `legal_name`, `preferred_name`, `employer`: strings; `birthday`: `YYYY-MM-DD`.
- `emails`, `phones`: arrays of 1–8 strings; browser owns phone formatting.
- `addresses.{home,work,shipping,billing}.{line1,line2,city,region,postal_code,country}`: strings, requested by part.
- `emergency_contact`: object containing only `name`, `relationship`, `email`, `phone` strings.
No other identifiers are accepted: passwords, one-time codes, card, bank and
government ID numbers are banned. Neither store nor person should hide secrets
under ordinary field names; arbitrary text cannot be classified perfectly.
## Owner answers and lifecycle
Unknown fields are asked once: reply with canonical JSON text `{"values":{"birthday":"1990-02-03"},"keep":true}`. `keep:false` uses values without store retention; omitted fields are skipped, never guessed or re-asked. With consent, `store.details_save {id,values,source:"owner",date,recorded_at_us}` expects `store.details_save_result {id,saved:true}` before continuing. `date` is the face's time string; recorded time is deterministic runtime time. The question warns that private journal copies cannot reliably be removed, even without store retention. Missing/invalid replies never guess values.
Cogent replies mark `form_details_waiting:true` while asking, false otherwise. Only for that Cogent and at most five minutes, Babybear preserves structured answers up to 8 KiB without conversation truncation and refuses oversized ones. Otherwise Babybear handles messages as before. During an active form, object or fenced text and text naming `"values"`/`"keep"` fail closed locally when malformed or out of phase, including duplicate answers during lookup, save and dispatch. Unrelated questions and other task results pass through. Say `Cancel` (case and punctuation insensitive) in any phase; owner/browser waiting expires in five minutes. Every terminal outcome retains bounded closure metadata: missing-fields results remain local, and so does, for one hour after the form's last activity, any text an active form would hold back (later only answers naming `"values"`). Babybear shows a form's reply also after later questions, without replacing their answers.
## Compatibility and qualification
Old saved conversations and messages remain readable. The Chromelet lane owns facts preservation, trusted scope, same-origin continuation and formatting. Both changes merge independently; leave this feature unconfigured until the matching browser change is available and qualified. No Mac change, release or deployment is included. `form_details_tests.rs` uses invented details and a fake store on a guest Host; installed browser/store integration belongs to that lane.
