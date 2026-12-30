# Try on the Mac

- Say **Launch Mindustry** with the game installed by Steam. Check that Steam starts the game, including when its library is on another volume listed in `libraryfolders.vdf`.
- Repeat through the `apps.launch` tool and check that the Computer app inventory includes the same game.
- Ask for a nonexistent app. The reply should say it was not found, offer nearby installed names, and not blame macOS; nothing should launch.
- Ask for an ambiguous installed name. Confirm the reply asks which app, without launching either.
- Try an app that macOS refuses to open. A known permission denial should say macOS blocked it; an ordinary start failure should say the app was found but failed to start.

A successful request confirms dispatch, not that a game window is visible. Steam may show its own update, login or launch dialog. Verify the visible game separately when qualifying a release candidate.

## Talk HUD in press-again mode

- Hide Babybear, turn on **Toggle mode** in Settings > Voice, press the talk key and let go. The HUD should say **Listening · press again to send**, also with Text size at its largest, with no clipped text; VoiceOver should announce the same. The next press sends.
- Turn **Toggle mode** off and hold the key. The HUD should say **Listening · release to send**.

## Several Gmail accounts

- With Gmail already connected before the update, open Settings > Plugins: the account is listed as **Default** with its address, without signing in again.
- Choose **Add** and sign in to a second Google account. Both should be listed, and a search should still read the first one. This has not been tried live: check that the first sign-in keeps working.
- **Make default** on the second, ask about mail, and check that the answer is from that mailbox. Quit and reopen: the choice stays.
- **Disconnect** one: the other stays and still answers.
- Check the account rows in light and dark, at the smallest window and the largest Text size.
