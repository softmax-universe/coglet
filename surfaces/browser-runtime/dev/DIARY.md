# Local Diary verification

Run `node surfaces/browser-runtime/dev/diary.test.mjs` with Playwright on `NODE_PATH`.
Like `settings.test.mjs`, this serves the real page, controller, fetch and composite
adapter over loopback HTTP. Cookie accounts and retained storage are synthetic.
It is not a service-executable or live qualification. Set `PAGE_BRIDGE_GUEST` as
described in [SETTINGS.md](SETTINGS.md) to include the real page bridge guest.

The server owns IDs, timestamps and oldest-unpinned retention. The page replaces
its list with the full Diary response, keeps drafts in memory only and sends only
new-entry fields or a pinned/owner_note patch. Unknown stored fields are retained,
not echoed into writes. Conflicts refetch without repeating writes. A lost create
acknowledgement requires Fetch, review of the current entries, explicit reconciliation
and a separate explicit Create; fetching alone never enables duplicate creation.
The description exposes controls and IDs only, not private titles, notes or bodies.

Rollback: revert this slice's page/controller/navigation changes and remove
`diary.js`. There is no client storage migration, worker activation, scheduled
generation, activity/growth implementation or deployment change. Existing server
entries remain readable by previous consumers; there is no delete or content-edit
API here. Packaging, installed-service delivery and live authentication need
separate qualification; these local tests do not establish them.
