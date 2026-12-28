# ADR-0076: Harmless dialogs on six European languages

- Status: Accepted
- Date: 2026-12-28
- Supersedes / superseded by: Amends ADR-0068 (harmless steps in Chrome) and `spec/capabilities/browser-mcp-macos.md`

## Context

Under ADR-0068, every `role="dialog"` on any page whose `<html lang>` named a language
other than English was redacted and refused, because secret-detection word lists only
covered English. On German, French, Spanish, Portuguese, Italian and Dutch pages, that
made even harmless dialogs unreadable and unusable, even with approval.

## Decision

- Extend dialog secret detection in `spec/capabilities/browser-mcp-macos.md` to pages
  whose `<html lang>` names German, French, Spanish, Portuguese, Italian or Dutch, in
  addition to English.
- On English pages and pages in those six languages, a `role="dialog"` is redacted and
  refused if it asks for or shows a secret (password, passphrase, key, token, recovery
  phrase, code, PIN or TAN, or card, account or payment details) or if its text looks
  like one. In those six languages, social security, tax, ID, passport and driving
  licence numbers, authenticator apps and codes to scan count too.
- On a page that names any other language, or names none and shows no sign of English,
  every dialog remains redacted and refused.
- In a harmless dialog on a page naming one of those six languages, only reading,
  scrolling, writing in a field and choosing from a dropdown need no commit; any click,
  check, hover, drag or key press inside the dialog still requires a commit/approval.
- English dialog button rules from ADR-0068 remain unchanged.
- This is an exception to the rule that steps which can be changed back need no commit.
- `dismiss_banner` still closes a dialog under its own rules, and the rule for a dropdown
  that is a menu of actions holds in these dialogs too.
- A dialog on a page naming one of the six languages is judged with the English words for
  secrets as well as that language's. Only `<html lang>` picks the language.

## Alternatives

- Keep all non-English dialogs redacted and refused: leaves harmless dialogs on six
  common European languages completely unusable, even with approval.
- Allow unapproved clicks inside dialogs in those six languages: would require full
  non-English action-verb/destructive-button coverage, increasing the risk of pressing a
  destructive button without confirmation.

## Consequences

- Harmless dialogs on German, French, Spanish, Portuguese, Italian and Dutch pages can
  be read, scrolled, typed into and have dropdown options chosen without approval, while
  every click, check, hover, drag or key press still requires approval.
- Secret detection relies on hand-maintained word lists for those six languages in
  addition to credential fields, payment/sign-in frames and pattern checks; a secret
  phrased with unlisted words and no structural cue could be readable.
- A `lang` on a dialog or a part of it is not looked at. Text there in a language without
  word lists, on a page that names one of the six, could show a secret that goes unnoticed.
- A dropdown is known as a menu of actions by English words in its name or by having no
  name. A menu named only in another language may not be recognized. Option names are
  also matched against English sensitive verbs and words only: even in a recognized
  menu of actions, delete or send written in one of the six languages (such as
  `Löschen`, `Supprimer` or `Senden`) needs no commit. Both gaps allow a choice that
  may act at once without approval.
- Companion implementation: `softmax-universe/chromelet#188`.
