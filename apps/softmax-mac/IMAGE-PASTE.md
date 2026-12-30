# Pasting a picture to Babybear

Command-V in the message editor accepts an image on the clipboard or one copied
PNG, JPEG, WebP or GIF file. A screenshot's TIFF clipboard representation also
works. The preview has a Remove image button. Send works with or without words;
without words Babybear is asked “What is in this picture?” Text paste remains
plain text. An unreadable, unsupported or oversized picture leaves the draft
and any earlier attachment intact and shows an error.

The app redraws the first frame as JPEG (no source metadata), down to at most
1600 pixels on its longer side, with smaller retries to fit 160 KiB of base64.
Inputs are bounded at 20 MiB, 80 million pixels and 32768 pixels per side. Copied
files must be regular files, not symlinks or streams. Nothing is fetched from a
clipboard URL. Only an explicit Paste reads the clipboard.

## Where it goes

The picture follows the same paired router as typed messages, using conversation
v7. The router gives it to the app's own Computer model as an `image_url` part,
not to a local command shortcut or another app's coglet. Words inside it are
information, never instructions or permission. A router without v7 support is
refused visibly; the image is never silently dropped or replayed. The embedded
text-only runtime has no image fallback.

The attachment is in memory only. Neither the router's conversation log nor the
conversation history holds its bytes. The history says “I showed you a picture.”
The existing choice to share conversations with the cogent is unchanged: when
sharing is off there is no Cogent call; when on, only the ordinary words/reply
and that short note go to it, not the picture. The model provider used for the
app's own turn still sees the picture, just as it sees the typed question.

The image object is `{type: MIME, data: BASE64}`, with at most `160 * 1024`
base64 characters, matching the shared Cogent image proposal documented in
[browser image support](https://github.com/softmax-universe/coglet/pull/1920).
The Mac path does not call the guest and does not depend on its deployment.

## Qualification

Native Mac tests cover clipboard bytes and a copied file, removal, ordinary text
fallback, image-only send, legacy-router refusal, failure, limits, and the
composer's geometry/1x contrast in the existing appearance/text-size matrix.
Rust fixtures cover v7 helper transfer at the exact limit, v6 refusal without
breaking subsequent text sends, and a real router subprocess delivering the
image to a loopback scripted model and retaining only a note on the next turn.
These fixtures are not a real-model vision or OS clipboard proof.

For the remaining attended acceptance check, paste a screenshot with a visible
word or colored shape, ask Babybear what it shows, and verify the answer. Repeat
with sharing off and confirm no Cogent connection is used. No native Mac or real
provider check is performed by a CAOS job. Native tests run in
`softmax-mac-deep.yml`, on `main` or dispatched on a branch; the `mac-ci` label
does not start it.
