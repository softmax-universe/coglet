# ADR-0068: Scripts for working buttons and widgets, approved one by one

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 (companion adapters), ADR-0057 (Chrome tools for the paired router) and ADR-0064 (edit any page in Chrome)

## Context

ADR-0064 lets Softmax change how a page looks and what it says, but nothing it adds works when pressed.
The owner wants to be able to rewrite a page completely, as a Chrome extension can. ADR-0049 bans page
JavaScript. Asked whether to lift that for buttons and widgets, the owner chose real scripts, with a
question each time.

## Decision

- **One operation, `browser.add_script`**, runs JavaScript that the model wrote on a task tab's page, once. It is offered
  on the paired router's route alone. The guest contract stays as it is: `browser.commit` still refuses a script step,
  so no other coglet can send one.
- **The person sees the code and approves it, each time.** The app's card shows the whole script, as plain text that wraps, next to the
  site and the model's own sentence. Code with characters that hide or reorder text is refused without a card. The
  approval holds for that exact code on that page as it is. A no counts for the rest of the turn.
- **Chrome's User Scripts API runs it.** The Chrome Web Store allows code from outside the package only there. Chrome gives an
  extension this API only while the person's own switch for it is on. The extension's settings page explains it.
- **The code runs apart from the page's code**, in a world whose policy blocks the network, `eval`, pictures from an address
  and messages to the extension. In that world the ways to send a form, press a key, or press what sends, buys or
  deletes throw an error. The site's own code and approved steps are not touched.
- The extension refuses script tags, frames, `on…` attributes and `javascript:` addresses in the code, and any script on sensitive
  sites or pages with password or payment fields.
- **Nothing is kept.** The script ends with the page. `keep` (ADR-0066) doesn't store it.

## What this doesn't protect against

The fence stops mistakes. It is no jail: code that means to get out can, for example with a style that loads a picture, or by
putting an attribute's name together in pieces. Code can also open an address, which can carry the page's words along, and a
timer it started goes on after Stop, until the page reloads. A page can mislead the model into writing such code. So the
person's yes to what they read is the protection, and the card must never show less than what runs. Letters of two alphabets that
look the same are not caught.

## Alternatives

- **A fixed set of widgets**, described as data. Safe without a card, but never what the person asked for next.
- **`chrome.scripting` or a script tag.** The first runs only packaged functions, and the second is against the store's rules. Both fail on sites with a strict policy.
- **A step in the guest's `browser.commit`.** Coglets that may press a button would then be able to send code, too.
- **Approving once for a site.** Then a page could have the next script written without anybody reading it.

## Consequences

- The store listing has to say that the extension runs code from outside its package, and why.
- The person has to turn on "Allow User Scripts" once. Until then the operation answers `turned_off`.
- It needs Chrome 135 or newer.
- A widget is gone after a reload. Keeping one would need its own decision.
