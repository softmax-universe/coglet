# Local activity snapshot verification

Run `node --test surfaces/browser-runtime/dev/activity-log-unit.test.mjs` and, with
Playwright on `NODE_PATH`, `node surfaces/browser-runtime/dev/activity-log.test.mjs`.
Set `PAGE_BRIDGE_GUEST` as described in [SETTINGS.md](SETTINGS.md) to include the
real page bridge guest. The test uses production HTTP fetch, page/controller and
composite dispatcher with a synthetic loopback service and cookie accounts. It
is not service-executable, installed packaging, native or live-service proof.

Signed-in Activity uses only `GET /v1/connect/log?kind=diary&q=discovery&limit=100`
(with the chosen filters), never raw state or telemetry bypasses. Kind matching
is exact; unknown kinds produce no rows. Search is a server-side case-insensitive
substring filter. The unsigned limit defaults to 100, clamps to 1–500 (zero to 1),
and malformed or overflowing values are refused. Responses are
`{entries:[{id,kind,ts_ms?,summary?,status?,detail?}]}`; unknown fields are retained
in memory. Missing summaries use supplied title/text/content/message/body only,
up to 280 characters. Missing metadata is unavailable, not inferred.

Each refresh replaces the snapshot, sorted by numeric timestamp descending with
untimed rows last. A source may return a bounded tail rather than full chronological
history. Fallback IDs are not stable cursors. No append, write, pagination, SSE,
lifetime counts, latency or growth/enriched-memory claims are added. A browser
403 can intentionally withhold private telemetry and is shown as unavailable.

Controls share the existing composite page adapter: `navigate log`, `log-refresh`
and `log-filter kind|q|limit TEXT`. Navigation waits for its fetch and reports
refusal rather than success on a failed Activity fetch. Descriptions expose only
controls, never entries, IDs, filters or server error bodies. Filters and snapshots
are memory-only, cleared on session changes; pre/post cookie checks and session
epochs fence held replies. Hidden panels refuse actions. Private panel pointer
and selection text is excluded from retained descriptions.

Rollback: revert this slice's page/controller/navigation/pointer integration and
remove `activity-log.js`. No storage migration, worker, template, runtime,
permission, server data, deployment or release change is involved. Existing
Settings, Diary, appearance, presence and page bridge contracts remain in place.
