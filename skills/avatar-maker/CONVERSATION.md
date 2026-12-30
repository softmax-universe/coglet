# Private conversation previews

This is a reusable adapter, **not installed conversational-host integration**.
[Connect binding](CONNECT.md) supplies the scoped producer entry point, closed
tool registration and capability-gated browser mount, with remaining activation
requirements spelled out.
`conversation.py` wraps the existing Maker; `avatar-options.js` renders its
responses as private compact color portraits using the gallery's shared bear
catalog and drawing code. No changes to Customize, Stage or active-face ownership
are needed. This can merge independently of the WebGL2 stage replacement.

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

Portraits are explicitly labelled **compact color previews**, not BEA1/native
renders. They display the gallery bear silhouette and resolved head palette.
Outfits, styles and behavior keys remain validated data and are named in each
caption but are not visually rendered. Unknown geometry is refused rather than
silently drawn as another bear. No native fit, animation, clothing, rig parity,
GPU performance or active appearance change is claimed. This does not remove
the Customize deployment hold or qualify its 3D renderer.

The host adapter is outside this library. Until it registers the dispatcher,
delivers private responses and supplies segregated person controls, asking an
installed Cogent cannot reach this UI. Tests use a disposable transport fixture,
not a production identity/session adapter. No service is contacted or deployed.

## Runnable integration proof

From the repository root, with Python 3.12, Node and Playwright installed:

```sh
python3 -B -m unittest discover -s skills/avatar-maker -v
ruff check skills/avatar-maker
# Install Playwright outside the source tree if it is not already available:
npm install --prefix /tmp/avatar-test playwright@1.65.2
NODE_PATH=/tmp/avatar-test/node_modules node surfaces/browser-runtime/dev/avatar-options.test.mjs
```

The Chromium test drives actual Maker requests through the conversation adapter,
checks three visible canvas portraits, nonempty pixels and changed pixels after
a follow-up revision, rejects synthetic selection, selects via a browser click,
checks exact retained selection, rejects stale revision, undoes and checks owner
isolation. The fixture supplies the separate person channel; it is not proof of
production authentication. There is no network/model cost beyond local tooling.
