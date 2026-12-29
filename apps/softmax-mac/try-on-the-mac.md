# Try on the Mac

## Native extension enable (not yet verified with an installed extension)

- With Chromelet 0.39.186 or newer paired and its toolbar switch OFF, ask for a browser action. The native card offers **Turn on and continue** only after a supported status reply. Clicking it still requires native confirmation.
- Allow: the switch becomes on and a new request starts with fresh task ownership and browser approvals. No previous action, approval or watching is restored. Check already completed steps are not blindly repeated.
- Decline, close, time out, press Stop, cancel the conversation or disconnect while status/confirmation/enable is pending: nothing continues and no late card returns.
- With an older extension, unsupported/malformed status or `can_enable: false`, expect only OK and manual toolbar instructions. A lost enable reply offers manual recovery, never an automatic resend.
- Check both cards in light/dark and full-screen Spaces, including readable, unclipped text and Return declining.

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

## Live bears

- In Settings > General, pick **Bramble** and **Tuxedo**. Check the preview and the floating bear: size, framing, fur, and that nothing is clipped.
- Try each of the ten bears and eight color schemes, and switch during a spoken reply. The reply should not stop.
- Talk to the bear: listening, then speaking with the mouth following the voice. Ask something slow; after about 12 seconds it should change to its long wait until the answer.
- Turn on Reduce Motion. Each state should be a still pose.
- Hide Babybear or cover its window and check in Activity Monitor that Softmax stops using the GPU.

Still outstanding, not checked without a Mac:

- On a quiet Mac, measure GPU time per frame at 480 px. The goal is about 1 ms, tuning scale and fur layers on Nimbus, Biscuit, Cocoa and Bramble, then checking the other bears.
- Check the peek lids of Pop and Luna.
- Check Luna's contrast in the blue color scheme.
