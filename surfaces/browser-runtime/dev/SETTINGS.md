# Local owner settings verification

With Playwright available on `NODE_PATH`, run `node surfaces/browser-runtime/dev/settings.test.mjs`
from the repository root. The loopback HTTP server serves the production page and JavaScript;
only account/settings storage and the runtime Worker are synthetic. No live service or model
is used. The test covers conditional partial writes, full-current conflicts, uncertain commits,
reloads, account changes, Unicode limits and the composite page adapter.

For the complete guest roundtrip, build the test executable using
`cargo test --locked --manifest-path surfaces/browser-runtime/guests/Cargo.toml --features page_bridge --no-run --message-format=json`.
Set `PAGE_BRIDGE_GUEST` to its reported executable when running the same browser test. It
pipes synthetic requests through the real guest's ignored `browser_roundtrip_fixture` test,
the production page dispatcher, HTTP saves, and the guest's correlated reply handling.
The ignored test is a local harness, not a skipped qualification claim or automatic CI addition.

Rollback is removal of `settings.js` and its page/navigation integration. No stored-data
migration is needed. Only text settings and memory pause are exposed; personality execution,
scheduled diary and installed-service delivery are not qualified by these local tests.
