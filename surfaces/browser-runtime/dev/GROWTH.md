# Local Growth verification

Run `node --test surfaces/browser-runtime/dev/growth.test.mjs` and, with Playwright on
`NODE_PATH`, `node surfaces/browser-runtime/dev/growth-page.test.mjs`. Set
`PAGE_BRIDGE_GUEST` as described in [SETTINGS.md](SETTINGS.md) to include the real page
bridge guest. Accounts and the server are synthetic: this is not service-executable,
installed packaging, native or live-service proof.

The signed-in Talk view reads `GET /v1/connect/growth` and never writes. `entries`
(at most 100 objects, oldest first) is required. `adoption {created_at_ms, day_count}`,
`counts {talk_turns, diary_entries, journal_entries}`, `memory {notes, journal:[{t, did}]}`
and `milestones` are optional: an absent or misshapen one is shown as unavailable, not as
zero, and does not remove the rest. Counts are what is stored now, not lifetime totals.
An entry's own `status` wins; without one, only the patch and forge kinds give one, and
everything else is observed. Events are ordered by reported time for display. There is no
cursor, pagination or stream.

Controls share the composite page adapter: `navigate growth` and `growth-refresh`, which
wait for the answer. Descriptions expose the controls only, and selection and pointer text
of the section is left out. The snapshot stays in page memory and is cleared on a session
change; the account is checked before and after each request.

Rollback: revert `growth.js` and its page, navigation and pointer integration. No stored
data or server contract changes.
