# ADR-0074: The adoption page keeps its own bear

- Status: Proposed. The trial for people at Softmax works this way; the owner decides whether it stays.
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0072 (one active face in each place).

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

## Verification

`surfaces/browser-runtime/dev/playground.test.mjs`: the bear shows while the app runs, on the
left, and does not take the talk key.
