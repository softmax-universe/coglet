---
id: browser-extension-data-apis
kind: spec
status: proposed
created: 2026-12-22
origin: human:daveey
subsystems: [spec_docs]
requires_human_choice: true
---

# Downloads, Bookmarks, History and Cookies for the Browser Adapter

- **Related contracts:** [browser capability](../../../spec/capabilities/browser-mcp-macos.md), [ADR-0049](../../adr/0049-softmax-mac-companion-adapters.md)

## 1. Problem & Measurable Target

A coglet can drive pages but cannot use the browser's own data. The target is one
Chrome API per change, in the order below. Each has typed inputs, a typed result
and tests in real Chromium. Two existing rules stay: no arbitrary JavaScript, and
a native confirmation for each sensitive step.

| Order | API | Status | Operations |
| --- | --- | --- | --- |
| 1 | `chrome.downloads` | in the capability spec | `download` step in `browser.commit`, `browser.downloads` |
| 2 | `chrome.bookmarks` | next | search, create |
| 3 | `chrome.history` | needs approval of section 2 | search |
| 4 | `chrome.cookies` | needs approval of section 2 | list without values, delete |

Bookmarks come before history and cookies because they are the least sensitive of
the three. Creating one is visible and easy to undo.

## 2. Proposed approval for history and cookies

Both reveal what the person does outside the task, so three separate gates apply:

1. **Off by default.** `history` and `cookies` are optional Chrome permissions. The
   person turns each on in the extension's options page.
2. **Separate grants.** The catalog gets `browser.history` and `browser.cookies`
   entries. Holding `browser.control` or `browser.sensitive` gives neither.
3. **A native card for every request.** It uses the prepare, confirm and execute
   path of `browser.commit`, so a coglet cannot waive or reuse an approval.

| | History | Cookies |
| --- | --- | --- |
| Input | search text, start and end time, at most 50 results | one origin; for delete, also the cookie names |
| Card shows | the search text, the time range and the result limit | the origin, and the names to delete |
| Result | URL without query, title, last visit time | name, domain, expiry and flags |
| Never | origins off the allowlist, deleting history | cookie values, setting a cookie, other origins |

Cookie values stay out because a session cookie is a credential. ADR-0049 keeps
credentials inside adapters. Returning them would relax that rule and needs its own
decision.

**The choice to make:** ask for every request (proposed), or ask once per task and
data type. Asking once is less interruption, but a coglet misled by a page could then
search all allowed history without the person seeing it.

## 3. Acceptance

For each API: the closed CDDL records and generated bindings, extension unit tests, a
real Chromium test, and a Swift adapter test that a declined card has no effect.
