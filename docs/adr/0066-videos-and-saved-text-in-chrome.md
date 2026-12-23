# ADR-0066: Control videos and save text from Chrome tasks

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0057 (Chrome tools for the paired router)

## Context

"Play it at double speed", "turn on subtitles" and "save this table as a CSV" had no tool.
A video's controls are often not real buttons, and the only way to get a file was a
download that the site itself offers.

## Decision

- The app offers the paired router `browser.media` and `browser.save_text`. The extension
  answers them as `task.media` and `task.save_text`. Like the tab operations of ADR-0065,
  they exist only on this route and are not guest operations.
- `browser.media` works on the media elements of a tab in the task: play, pause, seek,
  speed, volume, mute and captions. The one control it may press is the player's own
  captions button, outside any form or link, and never on a sensitive site.
- `browser.save_text` writes text from the planner as a new file in Downloads. The name has
  no folder and ends in `.csv`, `.tsv`, `.txt`, `.md` or `.json`, so nothing runs when it is
  opened. It never replaces a file. A file holds at most 1 MB, and a task at most ten.
- There is no card for it. The person asked for the file, its text is our own answer, and it
  can be deleted. A download from a site still asks every time.
- A `chrome_code` script can save the rows it collected. It writes the CSV itself, with
  quoting, and marks cells that a spreadsheet would run as a formula as text.

## Alternatives

- Steps in `browser.batch`: that is the shared contract, and guests need neither.
- Writing the file from the app: it would need its own folder permission on the Mac.

## Consequences

- Players inside frames and closed shadow trees can't be reached.
- Chrome starts sound only in a page that the person has used, and loads a video only once
  its tab has been in front. The planner is told to hand the tab over in both cases.
- Text that a page wrote can end up in the file, as it can in an answer.
