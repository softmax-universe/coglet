# Private conversation previews

This is a reusable adapter, **not installed conversational-host integration**.
[Connect binding](CONNECT.md) supplies the scoped producer entry point, closed
tool registration and capability-gated browser mount, with remaining activation
requirements spelled out.
`conversation.py` wraps the existing Maker; `avatar-options.js` renders its
responses as private 3D portraits, drawn by the browser runtime's 3D bear renderer
(`babybear/bear-stage.js`, `stills()`). The cards have their own WebGL context and
canvases, so neither the active face nor Customize is touched.

## Trusted host contract (integration still required)

1. Bind `Maker(private_store, authenticated_owner)` and `Conversation(maker)`
   in the host, never using model arguments for either binding. Keep owner-bound
   instances out of global/shared conversation state. Close the Maker on teardown.
2. Register `Conversation.tools` on the host's existing trusted Cogent tool
   dispatcher. Invoke `request(name, arguments)` only for those four names.
   Do not expose the adapter's other Python methods to the model. Rich prose
   must be translated into the existing bounded brief grammar or structured edits;
   this code adds no language model, tool grant or provider.
3. Deliver the result only to the requesting owner's authenticated conversation.
   Its shape is `{candidates: [preview], current: {revision, selected}}`;
   each preview adds `visual: {avatar, palette}` to Maker's validated data sampler.
   Palette roles are resolved against the candidate's bundled geometry. No
   filesystem locations, URLs, owner identifiers or executable content are sent.
4. Import `avatarOptions` from the browser runtime's `js/avatar-options.js` and
   mount it inside that private conversation. Call `show(response)` for make,
   edit and preview responses. Current-only responses have no candidate cards.
   Do not pass this data to public logs, the public gallery or telemetry. Clear
   the view on sign-out, owner/conversation switch or teardown; ignore late
   responses belonging to an ended owner session before calling `show`.
5. Supply `person(action, body)` through **separate authenticated person-control
   ingress**, not the model request dispatcher. Only exact displayed tokens may
   be selected. Map `select` to `Conversation.select(candidate, expected_revision)`
   and `undo` to `Conversation.undo(expected_revision)`. Return authoritative
   `{revision, selected}`. Never accept an owner/role/consent flag as authority.
   The host must enforce its existing session, origin, CSRF and person-ingress
   controls, fail closed when it cannot distinguish person and model, and scope
   every lookup to the authenticated owner. Browser `isTrusted` is defense in
   depth, **not** server authentication or a new permission.
6. Keep these responses private/no-store. A transport failure may follow a commit:
   refresh authoritative state instead of claiming failure or blindly retrying.
   Preserve Maker's revision conflict and quota refusals. Selection and undo
   append authoring revisions only, never call an appearance/install/export API.

The existing appearance endpoint accepts catalog names, not arbitrary custom
palettes, pack parts or candidate handles. Do not squeeze private drafts into
those string fields. Applying a full pack to the active face remains separate.
No new server route or model permission is supplied by this slice.

## Visible limitations

A card is a still, settled 3D portrait of a bear in the candidate's colors:

- Only the ten BearKit bears can be drawn, and Maker makes three of them
  (Biscuit, Pebble, Bramble). Any other type gets a card that says there is no
  preview, with no picture and no selection button.
- Outfits, styles and behaviors are validated data and are named in each caption,
  but are not drawn. The pack's own outfit meshes have no browser renderer.
- As with a color scheme, eyelid and lash colors are derived from the fur, so a
  revision of only `lid` or `lash` does not show.
- Without WebGL2, if a model does not arrive or if the context is lost while
  drawing, the card keeps the flat color bear and says that 3D is unavailable.
- A portrait is not a native (BEA1/Metal) render and proves nothing about native
  fit, animation, clothing, GPU performance or an installed appearance.

The host adapter is outside this library. Until it registers the dispatcher,
delivers private responses and supplies segregated person controls, asking an
installed Cogent cannot reach this UI. Tests use a disposable transport fixture,
not a production identity/session adapter. No service is contacted or deployed.

## Runnable integration proof

From the repository root, with Python 3.12, Node 22 and Playwright installed:

```sh
python3 -B -m unittest discover -s skills/avatar-maker -v
ruff check skills/avatar-maker
# Install Playwright outside the source tree if it is not already available:
npm install --prefix /tmp/avatar-test playwright@1.65.2
/tmp/avatar-test/node_modules/.bin/playwright install --with-deps chromium
NODE_PATH=/tmp/avatar-test/node_modules node surfaces/browser-runtime/dev/avatar-options.test.mjs [SCREENSHOT.png]
```

The fixture is disposable: the test makes a Maker store in a temporary directory,
builds the models into another one with `dev/bear-models.mjs`, serves `web/` on a
loopback port and draws with SwiftShader, so no GPU, account or service is needed.
It checks three distinct, shaded 3D portraits; changed 3D pixels after a
revision; isolation between owners and between conversations; the unsupported and
no-WebGL2 fallbacks; that nothing is drawn after close, clear or replacement while
a model is still loading; and that a saved appearance and an active 3D face stay
as they were, with no request but `GET`. It also rejects synthetic selection,
selects with a browser click, rejects a stale revision and undoes. The fixture
supplies the separate person channel; it is not proof of production authentication.

To drive the same previews through the real Cogent guest, build its test binary and
name it in `AVATAR_CHAT_GUEST`:

```sh
cargo test --locked --no-run --features cogent --manifest-path surfaces/browser-runtime/guests/Cargo.toml
```
