---
id: browser-extension-data-apis
kind: spec
status: implemented
created: 2026-12-22
origin: human:daveey
subsystems: [spec_docs]
requires_human_choice: false
---

# Downloads, Bookmarks, History and Cookies for the Browser Adapter

- **Related contracts:** [browser capability](../../../spec/capabilities/browser-mcp-macos.md), [ADR-0049](../../adr/0049-softmax-mac-companion-adapters.md)

## 1. Problem & Measurable Target

A coglet can drive pages but cannot use the browser's own data. The target is one
Chrome API per change, in the order below. Each has typed inputs, a typed result
and tests in real Chromium. Two existing rules stay: no arbitrary JavaScript, and
a native confirmation for each sensitive step. Section 2 sets how that confirmation
works for reading history and cookies.

| Order | API | Status | Operations |
| --- | --- | --- | --- |
| 1 | `chrome.downloads` | in the capability spec | `download` step in `browser.commit`, `browser.downloads` |
| 2 | `chrome.bookmarks` | in the capability spec | `bookmark` step in `browser.commit`, `browser.bookmarks` |
| 3 | `chrome.history` | in the capability spec | `browser.history` |
| 4 | `chrome.cookies` | in the capability spec | `delete_cookies` step in `browser.commit`, `browser.cookies` |

Bookmarks come before history and cookies because they are the least sensitive of
the three. Creating one is visible and easy to undo. `bookmarks` is an optional Chrome
permission too, so it is off until the person turns it on.

## 2. Approval for history and cookies

Both reveal what the person does outside the task, so three separate gates apply:

1. **Off by default.** `history` and `cookies` are optional Chrome permissions. The
   person turns each on in the extension's options page.
2. **Separate grants.** The catalog gets `browser.history` and `browser.cookies`
   entries. Holding `browser.control` or `browser.sensitive` gives neither.
3. **A native card once per task and data type for reading.** The first history
   search, or the first cookie list, in a task shows the card. A yes covers that data
   type until the task ends. It never covers the other data type, another task, or a
   later run. The Mac app holds the approval, so a coglet cannot create or extend it.

Deleting cookies changes the person's sessions, so it is a `browser.commit` step with
its own card every time.

| | History | Cookies |
| --- | --- | --- |
| Input | search text, start and end time, at most 50 results | one origin; for delete, also the cookie names |
| Reading card shows | that the task may search history on allowed sites until it ends | that the task may list cookies, without values, on allowed sites until it ends |
| Deleting card shows | not available | the origin and the names to delete |
| Result | URL without query, title, last visit time | name, domain, expiry and flags |
| Never | sites that are not allowed, deleting history | cookie values, setting a cookie, other origins |

Cookie values stay out because a session cookie is a credential. ADR-0049 keeps
credentials inside adapters. Returning them would relax that rule and needs its own
decision.

**Decided on 2026-12-22 by the owner:** one approval per task and data type for reading.
The accepted cost is that a coglet misled by a page could search more of the allowed
history in that task without the person seeing each search. The person's Stop ends the
approval at once.

## 3. Acceptance

For each API: the closed CDDL records and generated bindings, extension unit tests, a
real Chromium test, and a Swift adapter test that a declined card has no
effect. For history and cookies, also Swift tests that an approval ends with its task and
with Stop, and does not cover the other data type.
