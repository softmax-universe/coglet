# Softmax Mac design package

This is the **Companion** product design, not the signed application. Start with [the design of record](../../../docs/design/softmax-app.md) and [implementation plan](../../../docs/design/softmax-app-implementation.md).

The browser-era prototypes, icon explorations and November 24 audit captures have been retired. Native snapshot coverage lives in `apps/softmax-mac/Tests/DesignSnapshots/`; its verifier is `apps/softmax-mac/scripts/check-design-snapshots.py`.

## Files

- `AppIcon.svg`: editable 1024 master; `../Sources/SoftmaxApp/Resources/Assets.xcassets/AppIcon.appiconset/`: all ten macOS slots, generated directly by `generate-assets.py` and `../scripts/compile-design.py`.
- `MenuBar/`: 28 static templates (seven states × two point sizes × two scales) and 32 animation frame SVGs. Black alpha-only artwork; `animations.json` gives timing.
- `Face/`: seven layered poses and a presentation-only channel/motion specification. Expression protocol remains unspecified; do not treat these JSON keys as capability payloads.
- `DMG/`: 660×440 SVG and 1×/2× PNGs; app/Applications positions are specified in the design record.
- `Onboarding/`: three editable source illustrations.
- `DesignTokens.json`: color, type, space, radius and timing source. `DesignTokens.swift`: generated SwiftUI values.

## Reproduce

From repository root, with Python 3, [uv](https://docs.astral.sh/uv/) and Cairo installed:

```sh
uv run --with cairosvg==2.9.1 --with pillow==13.0.0 python apps/softmax-mac/Design/generate-assets.py
python3 scripts/check-assets.py
```

The generator rebuilds all exports from its vector definitions and the JSON token definition; preserve edits there before regenerating. The asset checker uses only the Python standard library, validates dimensions and PNG CRCs, the complete macOS slot set, SVG monochrome constraints, animation frame presence/variation, layered Face sources, Swift-token correspondence and text contrast. The `docs` CI job runs it on pushes and PRs.

## Native integration boundary

SVGs are editable sources, not a promise that `NSImage` can directly decode SVG. Compile template vectors to PDF or raster resources, set `isTemplate=true`, and test in native light/dark menu bars. `AppIcon.appiconset` validates structurally on Linux; Xcode `actool`, Swift compilation, Finder DMG placement, VoiceOver, TCC and real capture/playback require macOS CI/device testing. No signing/notarization/update-binary claim is made by this design package.
