# ADR-0067: Videos, pictures, saved text and watched pages in Chrome tasks

- Status: Accepted
- Date: 2026-12-23
- Supersedes / superseded by: Amends ADR-0057 (Chrome tools for the paired router)

## Context

"Play it at double speed", "turn on subtitles", "what does this chart show" and
"save this table as a CSV" had no tool.
A video's controls are often not real buttons, and the only way to get a file was a
download that the site itself offers.
"Tell me when it drops below 50" needs something that looks again after the task ended.

## Decision

- The app offers the paired router `browser.media`, `browser.picture`,
  `browser.save_text`, `browser.watch` and `browser.watches`. The extension answers them as
  `task.media` and so on. Like the tab operations of ADR-0065,
  they exist only on this route and are not guest operations.
- `browser.media` works on the media elements of a tab in the task: play, pause, seek,
  speed, volume, mute and captions. The one control it may press is the player's own
  captions button, outside any form or link, and never on a sensitive site.
- The app's bridge takes whole numbers only, so times are whole seconds and speed is a
  whole percentage. The planner converts them.
- `browser.picture` returns one picture of a page as a JPEG of at most 280 KB. The extension
  draws the element itself, not the screen, so the tab can stay in the background. It is
  page content: it goes to the model in a message that says so, as the tool result can hold
  only text, and the last two stay in the conversation. The traces don't hold it.
  Where the extension must fetch the image file itself, it sends no cookies and follows no
  redirect.
- `browser.save_text` writes text from the planner as a new file in Downloads. The name has
  no folder and ends in `.csv`, `.tsv`, `.txt`, `.md` or `.json`, so nothing runs when it is
  opened. It never replaces a file. A script can write 256 KB
  and a direct call about 20 KB, and a task at most ten files.
- There is no card for it. The planner is told to save only what the person asked for, and
  no code checks that. A page that talks it into a file gains little: plain text, under a
  new name, which can be deleted. A download from a site still asks every time.
- A `chrome_code` script can save the rows it collected. It writes the CSV itself, with
  quoting, and marks cells that a spreadsheet would run as a formula as text.

- `browser.watch` has the extension read one part of a page again, every 15 minutes to 7
  days, for 30 days at most, and show a notification of its own once the part changes,
  passes a number, or holds or loses a text. No model runs, and nothing leaves Chrome. It
  opens the page in a background tab under the person's site permissions, never on a
  sensitive site. There are at most 20. There is no card: the person asked for it, it only
  reads, and `browser.watches` lists and stops them. As with saved text, no code checks that
  the person asked.
- `browser.print` opens Chrome's print window for one page, after the task and in front. The
  person prints there or saves a PDF. Stop, a new turn or another page in that tab cancels it.
- `browser.aloud` reads a page's article, or a text, with the computer's voice, and can pause
  and stop. It goes on after the answer. The toolbar's Stop ends it.
- `browser.load_more` scrolls a page until its list has not grown for 5 seconds, for 12
  seconds at most. It reports only whether it grew, and never that a list is complete. None of these three returns words from the page.

## Alternatives

- Steps in `browser.batch`: that is the shared contract, and guests need none of them.
- Writing the file from the app: it would need its own folder permission on the Mac.
- `browser.screenshot`: it needs the tab in front and refuses most pages.

## Consequences

- A watch works only while Chrome is open, and reads the page as the person who is signed in.
  Opening a page can count as a visit there.
- Pictures and players inside frames and closed shadow trees can't be reached.
- Chrome starts sound only in a page that the person has used, and loads a video only once
  its tab has been in front. The planner is told to hand the tab over in both cases.
- Text that a page wrote can end up in the file, as it can in an answer.
