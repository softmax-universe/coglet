# Customize

The public Cogent page has Talk and Customize tabs. Customize reads and writes
Cogora's `/v1/connect/appearance` using the browser's existing session. Save
persists the choice on the Cogent; Undo restores the last saved draft. A failed
Save keeps the draft for retry. Colors and avatar are independent, including
when a saved avatar is unavailable in this build. Outfits are retained but not
offered until the renderer supports them.

This build offers today's Babybear and eight color schemes. It adds no second
renderer or avatar pack loader: the existing flat and WebGL renderers take
colors by role. Avatar creation, pack upload, custom scripts and shaders are
out of scope. A future picker should extend `babybear/looks.js`'s available
choices and reuse this tab, not replace the saved choice with its fallback.

## One face

The preview is explicitly a picture, not a face: it starts no runtime and has
no speech, microphone or talk key. Idle is still. Try animates for 2.4 seconds
only while the page knows its face is active. With the app/extension present,
unknown presence, or Reduce Motion it shows a still pose. The page's active
bear remains governed by ADR-0072 and ADR-0074.

## Verification

`dev/customize.test.mjs` exercises the real HTML, controller and renderer with
a fixture session API, at desktop and phone widths. It checks pixel changes,
Save, failed Save, Undo, reload, keyboard tabs, Reduce Motion, another active
face and unavailable saved choices. Pass a screenshot directory to capture
both widths. Cogora's `connect::tests::appearance` and placement tests cover
the real API and storage. This fixture does not replace a full browser-to-real-
Cogora integration run.

Reverting the UI restores Talk without changing the saved labels. Older
renderers ignore the choice; unavailable IDs remain saved.
