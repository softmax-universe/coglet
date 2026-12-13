# Softmax Mac design package

This is the **Companion** product design, not the signed application. Start with [the design of record](../../../docs/design/softmax-app.md) and [implementation plan](../../../docs/design/softmax-app-implementation.md).

Open [the clickable prototype](mockups/softmax-mac.html) directly in a browser. It has three composition directions, light/dark appearance, every surface state, Settings scenarios, keyboard search and a local Space-to-talk simulation. All content is sample data; no permissions, audio, hub requests or native changes occur.

## Files

- `AppIcon.svg`: editable 1024 master; `AppIcon.appiconset/`: all ten macOS slots.
- `MenuBar/`: 28 static templates (seven states × two point sizes × two scales) and 32 animation frame SVGs. Black alpha-only artwork; `animations.json` gives timing.
- `Face/`: seven layered poses and a presentation-only channel/motion specification. Expression protocol remains unspecified; do not treat these JSON keys as capability payloads.
- `DMG/`: 660×440 SVG and 1×/2× PNGs; app/Applications positions are specified in the design record.
- `Onboarding/`: three editable source illustrations.
- `DesignTokens.json`: color, type, space, radius and timing source. `DesignTokens.swift`: generated SwiftUI values.
- `concepts/`: eight source icon concepts and their small-size contact sheet.
- `mockups/screenshots/`: rendered state captures and template-image proofs; [screenshot gallery](mockups/screenshots.html).
- `mockups/verification.json`: enumerated browser checks, counts and native-boundary caveats in the design record.

## Native palette

The native app uses neutral macOS surfaces (`#F7F8FC` / white in light mode,
`#11131C` / `#1A1D2B` in dark mode), with an indigo light tint (`#4F46E5`)
and a purple dark tint (`#B5A4FF`). These implement the requested Softmax
blue/indigo-to-purple direction, rather than copying marketing-page CSS into
native controls. The live softmax.com marketing page can change independently;
these are explicit app tokens, not a claim of exact current CSS values.

Text, muted copy, links/tints, danger copy and filled-accent text are checked at
WCAG AA 4.5:1 on both app surfaces by `scripts/check-assets.py`. Increased
contrast retains the same tint, with native semantic foregrounds and explicit
selection/group outlines. Native accessibility audits and the four-theme
snapshot matrix remain independent gates. Historical icon/onboarding study
artwork is not recolored by this token change.

## Reproduce

From repository root, with Python 3, [uv](https://docs.astral.sh/uv/) and Cairo installed:

```sh
uv run --with cairosvg==2.9.1 --with pillow==13.0.0 python apps/softmax-mac/Design/generate-assets.py
bash scripts/check-assets.sh
uv run --with playwright==1.65.2 --with pillow==13.0.0 python -m playwright install chromium
uv run --with playwright==1.65.2 --with pillow==13.0.0 python apps/softmax-mac/Design/verify-mockups.py
uv run --with pillow==13.0.0 python apps/softmax-mac/Design/build-gallery.py
```

The generator rebuilds all exports from its vector definitions and the JSON token definition; preserve edits there before regenerating. The asset checker uses only the Python standard library, validates dimensions and PNG CRCs, the complete macOS slot set, SVG monochrome constraints, animation frame presence/variation, layered Face sources, Swift-token correspondence and text contrast. The `docs` CI job runs it on pushes and PRs. Browser checks launch their own Chromium and use page-targeted input only; no desktop keyboard injection.

Screenshot parameters: `?view=menu&state=listening&theme=dark&dir=companion&still=1`. `view` and `state` correspond to the visible selectors. Settings adds `scenario=denied` or another available scenario. `still=1` freezes menu frame playback. The capture harness asserts every modeled state in both themes was visited; it checks narrow overview layouts and real typing/shortcuts, not merely synthetic events.

The Settings Hub scenarios have mutually exclusive connection copy and actions. Connect opens a simulated identity-confirmation state with Cancel; confirmation returns to the connected sample, and Disconnect requires a separate confirmation. Coglets loading/error/empty replace the sample lifecycle rows rather than presenting unknown lifecycle as current. Retry enters loading; **Complete sample load** deterministically returns to the labeled sample rows (not a real runtime result).

The verifier asserts these semantic invariants for all four Hub and four Coglets scenarios in both themes, exercises the complete control round trips, and saves scenario-specific screenshots. The strengthened verifier rejects the pre-fix prototype. It still covers 94 surface/theme cases and 50 Settings scenarios; scenario selection/overflow alone is not sufficient evidence of state fidelity.

## Native integration boundary

SVGs are editable sources, not a promise that `NSImage` can directly decode SVG. Compile template vectors to PDF or raster resources, set `isTemplate=true`, and test in native light/dark menu bars. The HTML proofs show the exact alpha masks on two backgrounds but are **not AppKit screenshots**. `AppIcon.appiconset` validates structurally on Linux; Xcode `actool`, Swift compilation, Finder DMG placement, VoiceOver, TCC and real capture/playback require macOS CI/device testing. No signing/notarization/update-binary claim is made by this design package.
