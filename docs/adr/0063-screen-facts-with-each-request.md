# ADR-0063: Tell the router what the person is looking at

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0057 and ADR-0061 (Chrome tools for the paired router)

## Context

The paired router planned a request from its words alone. With a donation banner open in
front of the person and part of its heading selected, "remove the ads" got the answer that
there were no ads, and then an instruction to switch tabs and say "this tab". The person's
app, tab, selection, mouse and clicks were known to the Mac or to Chrome, and nobody asked.

Sending all of it with each request would put private page text in front of the model for
requests that have nothing to do with the page. It would also let any open page write into
the prompt, which ADR-0057 and ADR-0061 prevent.

## Decision

- The router asks the app for `context.now` as a request arrives, since the request may then
  wait for an earlier one or for the voice clean-up while the person moves on. Planning
  waits at most 1.5 seconds for the answer and goes on without it. The app answers this call
  at once, beside its other calls, which it answers one at a time. An answer that took over 2 seconds describes a later moment, so it is dropped.
  Then the model only learns whether Chrome or another app was in front as the person asked,
  which the hub knows by itself, and that the request waited. This is a capability that the app registers,
  but the planner never offers it to the model as a tool.
- The answer holds facts, and no words written by a page or a document:
  - the app in front, and the app under the mouse;
  - from the connected browser, the site of the front tab, how far it is scrolled, the kind,
    place and size of what covers it, how many characters are selected, the kind of field in
    use and the kind of thing under the mouse;
  - up to 8 clicks from the last 5 minutes: age, app or site, and kind.
- The router checks each of these again, against a fixed list of keys and fixed shapes for
  their values. It gives them to the model as data, in a message before the request.
- The page's own words come only when the planner takes the open tab for a request about it
  (ADR-0061). Its answer then has an `attention` part: the selected text, the thing under
  the mouse, the text of what covers the page, and what was clicked on that same tab and
  site. The rule that a turn which has read a page loses its other Mac tools applies as before.
- The planner no longer waits for the person to say "this tab". It takes the open tab when
  the facts show that the browser is in front and the request makes sense for a page. With
  another app in front, the facts leave out the page, and only a request that can only mean
  a web page takes the tab. The ban on using it for any
  other request stays.
- The instructions describe the situation and not trigger words: the person talks while
  looking at something and seldom names it, the planner has not seen the page until it takes
  the tab, and taking it changes nothing. They settle first where a request takes place, then
  say which fact answers which word, such as "this panel" for what covers the page. Earlier
  versions said to use Chrome when the person mentions it, listed "this page" and "my open
  tab", and said to ask when unsure. The model has no reasoning step, so it took those as
  passwords and asked for them.
- A front tab that no extension can read, the Chrome Web Store or one of Chrome's own pages,
  is named as such. The planner says so and does not offer to try again.
- With a page in front, the message with the facts also says to start with the open tab.
  As a backstop, a reply that still asks which tab or page is meant, or for certain words,
  before any tool was used is sent back to the model once. It costs one more model call, only for such replies.
  If that call fails, the first reply stands. With another app in front, or the switch off,
  asking is right and nothing is sent back.
- The facts carry the number of the front tab, for the host alone. If the tab taken is
  another one, or on another site, the planner is told that the person has moved on.
- The conversation keeps, with each of its last 8 requests, the site or app that the person
  was looking at then, so that a follow-up can mean it. The model gets these places with the
  facts, as data. They end with the conversation or when the switch is turned off.
- Clicks are kept in memory only, at most 20 for at most 10 minutes. They are never written
  to disk. Settings has one switch, "Know what I'm looking at". Off forgets them and stops
  the noting, in Chrome too. It is on by default, because the person asked for it.
- Left out: Softmax's own windows, password managers, private browser windows, blocked sites
  and sites that Chrome does not permit, password, payment and code fields, and what a
  form field holds. Text selected in a rich editor comes with the page, as in a snapshot. The Mac part uses no Accessibility or Screen Recording permission.
- The request to the extension is the fixed `browser.tabs` read with a host-only field in its
  private context. It starts no task and undoes no Stop, and an older extension ignores it.

## Alternatives

- A model tool that returns the facts: the model has to know that it is missing something
  before it asks, and in the case above it did not.
- Page title, selection and labels in every request: simpler, but it breaks the rule that a
  page speaks only in a turn that is about it, and sends private text for unrelated requests.
- A screenshot with every request: needs Screen Recording, and shows everything at once.

## Consequences

- The model provider learns the app and site in front, and where recent clicks were, with
  each Computer request.
- A site's owner chooses its host name, which is in the facts. The router keeps only the end
  of a long one, so a name can still carry a few words, in a message marked as data.
- If Chrome does not let the extension run in private windows, a private window in front may
  not be seen by it. The facts can then name the site of the normal window behind.
- A page can choose its own layout, so it can make itself look covered. That can only make
  the planner look at the page that the person already has open.
- Outside the connected browser Softmax knows the app, not what is selected or under the
  mouse in it. That would need Accessibility, and is left for later.
- The person can open another page in the same tab and site while a request waits. Only the
  mark that the request waited warns the planner of that.
- A page that is too busy to answer in time costs its part of the facts, not the request.
