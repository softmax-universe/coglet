# Web & Media Search

The built-in **Web & Media Search** plugin is enabled by default and can be
switched off in Settings → Plugins. Switching it off removes its catalog and
cancels in-flight calls through the existing plugin dispatcher.

- `web.search(query, limit?)`: Bing's public RSS search, with titles, HTTPS URLs
  and snippets. No API key or signed-in browser is used.
- `web.search_images(query, limit?)`: Wikimedia Commons bitmap images, with a
  direct image URL, dimensions, source page, `display_url` and `display_kind`.
- `web.search_videos(query, limit?)`: Wikimedia Commons videos, with direct and
  watch URLs, dimensions and duration in seconds (null when unknown). Use the
  returned watch page with `display.show(kind: "web", url: display_url)` rather
  than assuming AVPlayer supports WebM/Ogg. This is a Commons search, not a
  YouTube search or a promise that every requested subject has a result.
- `web.fetch(url)`: public HTTPS GET and UTF-8 HTML/plain-text/markdown extraction,
  without a browser tab, scripts, subresources, cookies or account credentials.

Queries are limited to 512 UTF-8 bytes; result count is 1–5 (default 3). Text is
limited to 8,000 UTF-8 bytes. Titles and snippets are bounded independently.
The headless transport admits URLs through `DisplayURLPolicy`, then additionally
requires HTTPS on port 443 with a DNS hostname. Each hop resolves and pins a
public IPv4 address for curl while retaining hostname-based TLS verification.
Private, loopback, link-local, reserved and numeric authorities fail closed.
IPv6-only origins are currently unavailable. Redirects are admitted independently
(up to three), response bodies are limited to 512 KiB and each transfer has a
15-second timeout. The system `/usr/bin/curl` runs without its config, ambient
proxy environment, cookies, authentication or automatic redirects. DNS resolution
uses the system resolver; its latency is not covered by curl's transfer timeout.
No new entitlement or macOS permission is required.

Results are untrusted data. The planner cannot run unrelated Mac actions after a
successful web read; media search only permits displaying the exact returned
URL/kind pair. After that read, new search queries are refused, and headless fetch
accepts only an exact URL returned by a search in this turn: changing its host,
path or query is refused. Fetched text cannot authorize further URLs. Existing
private-read and browser-page restrictions still apply. HTML extraction is a
linear scan, with extraction and RSS parsing performed off the main actor.
Search terms go to Bing or Wikimedia, and a fetch sends the URL to that origin;
these tools must not be used to disclose private data. Provider/network failures
are reported as unavailable, never fabricated empty successes. Pages requiring
JavaScript, authentication or non-UTF-8 decoding are not rendered by this tool.

Qualification: `WebToolsTests` covers strict arguments, public URL/IP admission,
wire bounds, redirect refusal/loops, extraction and provider fixtures. Rust
`computer::web` tests and `web_search_pairs_media_and_blocks_injected_actions`
cover grounded display pairing and injection refusal. Native bundle/runtime tests
remain Mac CI work; a Darwin cross-build is not a native execution proof.
