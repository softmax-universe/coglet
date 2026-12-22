# ADR-0060: Use every site the person allows in Chrome

- Status: Accepted
- Date: 2026-12-22
- Supersedes / superseded by: Amends the site list in ADR-0049 (browser bridge), ADR-0056 and ADR-0057

## Context

Two lists decided where Softmax could work in Chrome. The person allowed sites in
Chrome through the extension's setup page, and then had to add every site again
in Softmax Settings. The second list started empty, so the first request for any
site failed. People should not have to add each website by hand.

## Decision

- By default Softmax may use every `http` and `https` site that the person allowed
  in Chrome. Chrome's permission starts empty and only the person can give it.
- Settings has a list of blocked sites. A block covers the site's subdomains, both
  schemes and every port, and always wins.
- Settings has a switch, "Only use sites I choose", that brings back the list of
  exact origins. The app keeps a list that already exists, and the switch starts off
  for everyone.
- The app says so in each request with `all_sites: true`. The extension treats
  a missing or different value as false, so an empty or old rule still allows
  nothing. With `all_sites` the extension also checks Chrome's permission itself,
  because Chrome gives out tab titles, bookmarks and history without it.
- Unchanged: approval of each sensitive step, one approval per task for history and
  for cookies, both off until turned on, Stop, and the block on requests other than
  `GET` in task tabs. The approval card says "every site you allowed in Chrome" and
  names the blocked ones. The app asks again if the person unblocks a site or widens
  the rule after a card.

## Alternatives

- Ask in a card on the first visit to each site: still one step for each website.
- Copy Chrome's list into the app: a second record that can go out of date. The
  extension can ask Chrome each time.
- Keep exact-origin blocking: blocking `bank.example` would leave `www.bank.example`
  open, which is not what the person means.

## Consequences

- The site list was the limit on where a misleading page could send what the planner
  had read, by opening an address that contains it or typing it into a page. Now that limit is every site
  allowed in Chrome, unless the person blocks sites or chooses them. This includes
  approved history and bookmarks. Neither step needs an approval. Stop ends both.
- Softmax can open sites where the person is signed in without a mention of that
  site first. It still cannot submit, buy or upload without approval.
- "Every site" includes addresses on the local network and on the Mac itself.
- Compiled coglets with a browser grant follow the same rule.
- An extension from before this change refuses every site that is not on the old
  list. For a page, the app then says that the extension needs an update. History
  and bookmark searches just leave those sites out.
