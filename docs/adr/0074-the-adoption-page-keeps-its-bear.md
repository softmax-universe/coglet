# ADR-0074: The adoption page keeps its own bear

- Status: **Rejected (2026-12-23, David).** Nobody sees two bears. ADR-0072 holds on these pages too: "People with the app should already have a bear. It should just be done by the app." The pages worked as below for a part of that day.
- Date: 2026-12-23
- Supersedes / superseded by: Would have amended ADR-0072 (one active face in each place).

## Context

ADR-0072 allows one active face on a computer, and a web page's own comes last. On
`cogent.softmax.com` a visitor plays with a Cogent that would like to be adopted, and later
visits the one they adopted. The page is about that Cogent. Whoever has the Softmax app or
its Chrome extension would see the page without it, or with another bear in its place.

## Decision

**On the pages of `cogent.softmax.com`, opened as a tab of their own, the page's Cogent is
always drawn.** It is what the page shows and not one more face of the person's Babybear.

- **Beside the Softmax app's bear** it sits in the left corner, because the app's has the
  right one. The app keeps the talk key. The page listens only after a click on its
  microphone, and speaks only as an answer to its own visitor.
- **The Chrome extension** draws nothing in such a tab and leaves the talk key alone. It
  tells the page `{running: true}` only while the app runs. The address decides, so no other
  site can put a person's bear away.
- **Everywhere else**, also where one of these pages is in a frame of another site, ADR-0072
  holds unchanged.

## Alternatives

- **Only words on the page**, as ADR-0072 has it. Then the people who already use Softmax
  could not see what the page is for.
- **Let the app's or the extension's bear act on the page.** It is another assistant without
  this Cogent's memory, so the visitor would play with one bear and adopt another.

## Consequences

- With the app running there are two bears on the screen while this page is open.
- Until the extension follows this, its bear can show in the same tab as the page's.

## Instead

- While the app's or the extension's bear is there, the page draws none, and nothing on it
  asks for a Cogent or for adoption. The page explains itself to that bear and takes the same
  lines from a text field that its own Cogent uses.
- Still open: one Cogent for all faces, so that the bear that is there speaks for the
  person's own Cogent, or for the one to adopt.

## Verification

`surfaces/browser-runtime/dev/playground.test.mjs`: with the app's or the extension's bear
there is no other on the page, and the page's comes back when that one goes.
