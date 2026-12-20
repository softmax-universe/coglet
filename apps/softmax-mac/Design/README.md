# Softmax Mac design package

This is the **Companion** product design, not the signed application. Start with [the Softmax app design](../../../docs/cogent-design/softmax-app.md) and [companion architecture](../../../docs/design/softmax-mac-companion-architecture.md).

The browser-era prototypes, icon explorations and November 24 audit captures have been retired. Native snapshot coverage lives in `apps/softmax-mac/Tests/DesignSnapshots/`; its verifier is `apps/softmax-mac/scripts/check-design-snapshots.py`.

## Files

- `AppIcon.svg`: editable 1024 master; `../Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset/`: all ten macOS slots, generated directly by `generate-assets.py` and `../scripts/compile-design.py`.
- `MenuBar/`: seven static 18 pt @1x templates plus the five unique animation frame SVGs (repeated frames are shared); `animations.json` lists four frames per animated state and gives timing. Black alpha-only artwork; `scripts/compile-design.py` renders every native PDF from these.
- `Face/`: five distinct layered poses (listening reuses `idle`, sleeping reuses `thinking`) and a presentation-only channel/motion specification. Expression protocol remains unspecified; do not treat these JSON keys as capability payloads.
- `DMG/`: 660×440 SVG and 1×/2× PNGs; app/Applications positions are specified in the design record.
- `Onboarding/`: three editable source illustrations.
- `DesignTokens.json`: color, type, space, radius and timing source. `DesignTokens.swift`: generated SwiftUI values.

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
python3 scripts/check-assets.py
```

The generator rebuilds all exports from its vector definitions and the JSON token definition; preserve edits there before regenerating. The asset checker uses only the Python standard library, validates dimensions and PNG CRCs, the complete macOS slot set, SVG monochrome constraints, animation frame presence/variation, layered Face sources, Swift-token correspondence and text contrast. The `docs` CI job runs it on pushes and PRs.

## Native integration boundary

SVGs are editable sources, not a promise that `NSImage` can directly decode SVG. Compile template vectors to PDF or raster resources, set `isTemplate=true`, and test in native light/dark menu bars. `AppIcon.appiconset` validates structurally on Linux; Xcode `actool`, Swift compilation, Finder DMG placement, VoiceOver, TCC and real capture/playback require macOS CI/device testing. No signing/notarization/update-binary claim is made by this design package.
