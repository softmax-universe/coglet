# ADR-0075: Files for a page, chosen on the extension's card

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0049 (companion adapters), ADR-0057 (Chrome tools for the paired router) and ADR-0069 (coglets for Chrome tasks)

## Context

Many ordinary tasks need a file of the person's: a CV for an application, a photo for a listing, a document for a
message. Softmax could fill in everything else and then had to stop. A page or a model that can name a file could take any
file from the disk, so neither may.

## Decision

- **One operation, `browser.attach_file`**, asks for a file for one file field of a task tab's page. It takes the tab, the
  field and one sentence for the card. It takes no path, name or folder.
- **The person chooses the file on a card in the extension's own window**, and their Attach there is the approval. The card names the
  site and shows the chosen files before anything reaches the page. Choosing and approving are one step because the choice already names
  the file. A no counts for the rest of the task.
- **The extension shows the card, not the app.** Chrome's own file chooser gives the extension the content of the file alone, never its
  folder. The file does not pass through the app, the hub or a model.
- **Nobody else learns which file it was.** The answer says how many files were attached and whether the page moved on,
  wanted to send its form or asked a question.
- **The barrier against sending opens for five seconds, in that tab alone**, and only for requests that the page's scripts make, because many sites
  send a file as soon as it is chosen. The card says so. It closes early when the page moves on or the task ends or is stopped, also while the page is busy. A
  form that the page tries to submit then is still held back.
- The extension refuses fields that take a whole folder, pages with a password or payment field in the same dialog, and sensitive sites.
- The app waits for this one operation longer than for others, for as long as the card may be open. A change of the
  site lists in Settings ends the wait, the card and the task.

## What this doesn't protect against

In those five seconds the page's scripts can send anything they already have, not only the file. The person has just approved giving
that site a file, and the words Softmax typed there may go with it.

## Alternatives

- **A path from the model, shown on the app's card.** A page could then steer which file is offered, and a quick yes would hand it over.
- **The app's own file chooser.** The file would have to cross the bridge, which takes small messages only.
- **Chrome's file chooser on the page.** It opens only for the person's own click there, and the barrier would still hold the upload back.
- **Leaving the barrier shut.** The file then looks attached on many sites but never arrives.

## Consequences

- It needs extension 0.33.0. An older one answers that it does not know the operation, and the app says that it is out of date.
- Sites that take files only by dragging, or that make their file field only in the moment of a click, still leave this step to the person.
